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
    State(#[from] state_db::StateDbError),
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
    #[error(transparent)]
    Workspace(#[from] instrukt_core::workspace::Error),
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
    /// Earlier `<home>/backups/pre-migrate-*/state/instrukt.db` copies that
    /// still hold plaintext stored credentials from pre-schema-56 releases.
    plaintext_backup_dbs: Vec<PathBuf>,
    /// Whether any earlier plaintext backup copy also holds `enc:v1:` envelopes
    /// (requiring the existing `INSTRUKT_STATE_KEY` rather than generating one).
    plaintext_backup_has_envelopes: bool,
    pending_workspaces: Vec<PathBuf>,
    /// Stores this build cannot migrate: newer than it knows, or below their
    /// baseline.
    refused: Vec<StoreError>,
}

impl Pending {
    fn has_live_upgrades(&self) -> bool {
        !self.configuration.is_empty()
            || !self.stores.is_empty()
            || !self.legacy_review.is_empty()
            || !self.retired_runner_stores.is_empty()
            || !self.legacy_proposal_stores.is_empty()
            || !self.pending_workspaces.is_empty()
    }

    fn is_empty(&self) -> bool {
        !self.has_live_upgrades() && self.plaintext_backup_dbs.is_empty()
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

fn inspect_meta(path: &Path) -> Result<Option<std::fs::Metadata>, MigrationError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(MigrationError::BackupIo {
            step: BackupStep::Inspect,
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn inspect_dir(path: &Path, require_dir: bool) -> Result<bool, MigrationError> {
    let Some(meta) = inspect_meta(path)? else {
        return Ok(false);
    };
    if meta.file_type().is_symlink() {
        return Err(MigrationError::UnsafeBackupPath {
            path: path.to_path_buf(),
            reason: UnsafePath::SymbolicLink,
        });
    }
    if !meta.is_dir() {
        if require_dir {
            return Err(MigrationError::UnsafeBackupPath {
                path: path.to_path_buf(),
                reason: UnsafePath::NotADirectory,
            });
        }
        return Ok(false);
    }
    Ok(true)
}

fn inspect_plaintext_backup_dbs(home: &Home) -> Result<(Vec<PathBuf>, bool), MigrationError> {
    let backups_root = home.root().join("backups");
    if !inspect_dir(&backups_root, true)? {
        return Ok((Vec::new(), false));
    }
    let inspect_err = |source| MigrationError::BackupIo {
        step: BackupStep::Inspect,
        path: backups_root.clone(),
        source,
    };
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&backups_root)
        .map_err(inspect_err)?
        .map(|entry| entry.map_err(inspect_err).map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("pre-migrate-"))
        })
        .collect();
    entries.sort();

    let mut found = Vec::new();
    let mut has_envelopes = false;
    for dir in entries {
        let state_dir = dir.join("state");
        if !inspect_dir(&dir, false)? || !inspect_dir(&state_dir, false)? {
            continue;
        }
        let db_path = state_dir.join("instrukt.db");
        match inspect_meta(&db_path)? {
            Some(meta) if meta.file_type().is_symlink() => {
                return Err(StoreError::Symlink { path: db_path }.into());
            }
            Some(_) => {}
            None => continue,
        }
        if let Some(conn) = state_db::inspect_file(&db_path)? {
            let inventory = state_db::inspect_stored_credentials(&conn, &db_path)?;
            if inventory.has_plaintext() {
                has_envelopes |= inventory.has_envelopes();
                found.push(db_path);
            }
        }
    }
    Ok((found, has_envelopes))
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
    let (plaintext_backup_dbs, plaintext_backup_has_envelopes) =
        inspect_plaintext_backup_dbs(home)?;
    let pending_workspaces = instrukt_core::workspace::pending_v1_envelopes(home)?;
    Ok(Pending {
        configuration,
        stores: pending,
        legacy_review,
        retired_runner_stores,
        legacy_proposal_stores,
        plaintext_backup_dbs,
        plaintext_backup_has_envelopes,
        pending_workspaces,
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
    for path in &pending.plaintext_backup_dbs {
        report.finding(
            format!("pre-migration backup ({})", path.display()),
            "holds plaintext stored credentials from a pre-schema-56 release; run `instrukt install` to encrypt them in place",
        );
    }
    for path in &pending.pending_workspaces {
        report.finding(
            format!("workspace envelope ({})", path.display()),
            "schema_version 1 is older than this build's 2; run `instrukt install` to back it up and migrate it",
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
    let state_migrating_from_pre_56 = pending
        .stores
        .iter()
        .any(|(store, found, _)| store.file == home.state_db_file() && *found < 56);
    let live_cred = if state_migrating_from_pre_56 {
        if let Some(conn) =
            Store::state(home).read_as_found(instrukt_core::home::StoreAccess::Live)?
        {
            state_db::inspect_stored_credentials(&conn, &home.state_db_file())?
        } else {
            state_db::CredentialInventory::default()
        }
    } else {
        state_db::CredentialInventory::default()
    };

    // Resolve INSTRUKT_STATE_KEY before taking the pre-migration backup and
    // before acquiring state/writer.lock. Existing enc:v1: envelopes require
    // the existing key read-only so we never generate a mismatched key.
    let state_key = if live_cred.has_envelopes() || pending.plaintext_backup_has_envelopes {
        Some(state_db::StateCredentialKey::load(home)?)
    } else if live_cred.has_plaintext() || !pending.plaintext_backup_dbs.is_empty() {
        Some(state_db::StateCredentialKey::ensure(home)?)
    } else {
        None
    };

    let mut notices = Vec::new();
    let backup = if pending.has_live_upgrades() {
        let encrypt_state_backup = live_cred
            .has_plaintext()
            .then_some(state_key.as_ref())
            .flatten();
        let backup = back_up(home, now, &pending, encrypt_state_backup)?;
        notices.push(format!(
            "pre-migration backup written to {}",
            backup.display()
        ));
        Some(backup)
    } else {
        None
    };
    let mut completed = Vec::new();
    if let Err(source) = migrate_each(
        home,
        &pending,
        company,
        state_key.as_ref(),
        live_cred.has_plaintext(),
        &mut completed,
    ) {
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
    state_key: Option<&state_db::StateCredentialKey>,
    live_has_plaintext_credentials: bool,
    completed: &mut Vec<String>,
) -> Result<(), MigrationError> {
    for (store, found, known) in &pending.stores {
        let migrated = if store.file == home.history_db_file() {
            crate::history::migrate(home).map_err(MigrationError::from)
        } else if store.file == home.state_db_file() && *found < 56 {
            let legacy_read_back_watermarks = if *found < 51 {
                // Strictly after pre-migration backup and before opening state/instrukt.db
                // for v51 migration, pre-read legacy read-back watermarks read-only.
                match company {
                    Some(company) => company.legacy_read_back_watermarks(home)?,
                    None => std::collections::BTreeMap::new(),
                }
            } else {
                std::collections::BTreeMap::new()
            };
            let packet_ref_cb =
                |source: &str, boundary: &str| company.and_then(|c| c.packet_ref(source, boundary));
            let ctx = state_db::StateMigrationContext {
                legacy_read_back_watermarks,
                packet_ref: (*found < 51).then_some(&packet_ref_cb as &state_db::PacketRefFn<'_>),
                state_key,
            };
            StoreDb::open_migrating_with(store, &ctx)
                .and_then(|mut db| {
                    if live_has_plaintext_credentials {
                        db.reclaim_truncate()?;
                    }
                    Ok(())
                })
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
        if store.file == home.state_db_file() && *found < 57 && *known >= 57 {
            completed.push("Task model preferences retired. New starts and later firings use the role even when task text names a provider. Existing sessions keep their selection.".into());
        }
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
    if !pending.pending_workspaces.is_empty() {
        for path in instrukt_core::workspace::migrate_v1_envelopes(home)? {
            tracing::info!(
                event = "live_home_migrated",
                target = "workspace",
                path = %path.display(),
                from = 1,
                to = 2,
                "a workspace envelope moved to schema version 2"
            );
            completed.push(format!(
                "migrated workspace envelope {} from schema_version 1 to 2",
                path.display()
            ));
        }
    }
    for backup_db in &pending.plaintext_backup_dbs {
        let key = state_key.ok_or_else(|| {
            state_db::StateDbError::invalid(
                backup_db,
                format!(
                    "encrypting pre-migration backup requires {} in machine-local secrets.env",
                    state_db::STATE_KEY_SECRET
                ),
            )
        })?;
        if state_db::encrypt_stored_credentials_in_backup(backup_db, key)? {
            tracing::info!(
                event = "pre_migration_backup_credentials_encrypted",
                path = %backup_db.display(),
                "replaced plaintext stored credentials in earlier pre-migration backup copy"
            );
            completed.push(format!(
                "encrypted stored credentials in pre-migration backup {}",
                backup_db.display()
            ));
        }
    }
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
fn back_up(
    home: &Home,
    now: Timestamp,
    pending: &Pending,
    encrypt_state_backup: Option<&state_db::StateCredentialKey>,
) -> Result<PathBuf, MigrationError> {
    let backups_root = home.root().join("backups");
    ensure_owner_dir(&backups_root)?;
    let stamp = now.strftime("%Y%m%dT%H%M%SZ").to_string();
    let backup_dir = allocate_backup_dir(&backups_root, &stamp)?;

    let mut documents = vec![
        home.global_config(),
        home.agents_file(),
        home.agents_deployment_file(),
    ];
    documents.extend(
        pending
            .configuration
            .documents()
            .iter()
            .map(|document| document.path.clone()),
    );
    documents.extend(pending.pending_workspaces.iter().cloned());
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
        if source == home.state_db_file()
            && let Some(key) = encrypt_state_backup
        {
            state_db::encrypt_stored_credentials_in_backup(&destination, key)?;
        }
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

    fn seed_pre_v56_state_db(path: &Path, access_token: &str) {
        use instrukt_core::state_db::rusqlite::{Connection, params};

        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(include_str!(
            "../../../instrukt-core/src/state_db/schema-v45.sql"
        ))
        .unwrap();
        conn.execute_batch(
            "DROP TABLE company_issuers;
             DROP TABLE event_attempts; DROP TABLE event_parking; DROP TABLE handled_events;
             DROP TABLE consumer_cursors; DROP TABLE consumer_outcomes; DROP TABLE consumer_sources;
             CREATE TABLE worktree_submissions (project TEXT NOT NULL, worktree TEXT NOT NULL, submission_id TEXT NOT NULL, branch TEXT NOT NULL, head TEXT NOT NULL, session TEXT, submitted_at TEXT NOT NULL, PRIMARY KEY (project, worktree));
             ALTER TABLE stamps ADD COLUMN source_comment_key TEXT;
             DROP INDEX IF EXISTS stamps_decision_source;
             ALTER TABLE stamps DROP COLUMN source_comment;
             CREATE UNIQUE INDEX stamps_decision_source_key ON stamps (todo_id, source_comment_key) WHERE source_comment_key IS NOT NULL;
             DROP TABLE inbound_commands;
             ALTER TABLE reflections DROP COLUMN comments_since;
             ALTER TABLE runtime_inputs ADD COLUMN dispatch_command_id TEXT;
             CREATE TABLE github_mention_cursors (todo_id TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE, scope_key TEXT NOT NULL, target_number INTEGER NOT NULL, last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL, PRIMARY KEY (todo_id, scope_key));
             DROP TABLE review_asks;
             CREATE TABLE review_settlements (project TEXT NOT NULL, commit_id TEXT NOT NULL, standing TEXT NOT NULL, cause TEXT, changed_at TEXT NOT NULL, PRIMARY KEY (project, commit_id));
             CREATE TABLE review_versions (project TEXT NOT NULL, commit_id TEXT NOT NULL, version INTEGER NOT NULL, verdict TEXT NOT NULL, reviewer TEXT, model TEXT, recorded_at TEXT NOT NULL, findings TEXT, PRIMARY KEY (project, commit_id, version));
             CREATE TABLE review_exemptions (project TEXT NOT NULL, commit_id TEXT NOT NULL, basis TEXT NOT NULL, recorded_at TEXT NOT NULL, PRIMARY KEY (project, commit_id));
             CREATE TABLE review_derived_approvals (project TEXT NOT NULL, commit_id TEXT NOT NULL, derived_from TEXT NOT NULL, recorded_at TEXT NOT NULL, PRIMARY KEY (project, commit_id));
             ALTER TABLE connected_conversations ADD COLUMN turns_pruned INTEGER NOT NULL DEFAULT 0;
             CREATE TABLE conversation_turns (company TEXT NOT NULL, connector TEXT NOT NULL, conversation TEXT NOT NULL, turn TEXT NOT NULL, source_message TEXT, packet_ref TEXT, started_at TEXT NOT NULL, ended_at TEXT, PRIMARY KEY (company, connector, conversation, turn));
             CREATE TABLE connector_watermarks (company TEXT NOT NULL, connector TEXT NOT NULL, watermark_us INTEGER NOT NULL, PRIMARY KEY (company, connector));
             DROP TABLE conversation_messages; DROP TABLE conversation_context_receipts; DROP TABLE conversation_answers; DROP TABLE conversation_refusals; DROP TABLE conversation_missed_identities; DROP TABLE connector_read_back_seed; DROP TABLE conversation_relay;
             ALTER TABLE reflections ADD COLUMN sign_off_reflected INTEGER NOT NULL DEFAULT 0;
             CREATE TABLE review_gates (project TEXT NOT NULL, pull_request INTEGER NOT NULL, cause TEXT NOT NULL, asked_by TEXT, owner_actor TEXT, source_ref TEXT NOT NULL, head_commit TEXT NOT NULL, involved_at TEXT NOT NULL, todo_id TEXT, PRIMARY KEY (project, pull_request));
             CREATE TABLE review_owner_approvals (id INTEGER PRIMARY KEY, project TEXT NOT NULL, pull_request INTEGER NOT NULL, head_commit TEXT NOT NULL, owner_actor TEXT NOT NULL, source_kind TEXT NOT NULL, source_ref TEXT NOT NULL, source_url TEXT, writers TEXT NOT NULL, decision_words TEXT, carried_from_head TEXT, carried_by_session TEXT, recorded_at TEXT NOT NULL, UNIQUE (project, pull_request, head_commit));
             CREATE TABLE review_pull_heads (project TEXT NOT NULL, pull_request INTEGER NOT NULL, head_commit TEXT NOT NULL, todo_id TEXT, observed_at TEXT NOT NULL, PRIMARY KEY (project, pull_request, head_commit));
             CREATE TABLE review_input_cursors (project TEXT NOT NULL, pull_request INTEGER NOT NULL, scope_key TEXT NOT NULL, last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL, PRIMARY KEY (project, pull_request, scope_key));
             ALTER TABLE mcp_registrations ADD COLUMN signed_return INTEGER CHECK (signed_return IN (0, 1));
             ALTER TABLE mcp_sign_ins ADD COLUMN issuer_proof TEXT CHECK (issuer_proof IN ('named_return', 'accepted', 'signed_return'));
             ALTER TABLE mcp_sign_ins ADD COLUMN issuer TEXT;
             ALTER TABLE mcp_sign_ins ADD COLUMN key_set TEXT;
             ALTER TABLE mcp_sign_ins ADD COLUMN id_token_algorithms TEXT;
             CREATE TABLE outside_call_counts (hour_utc TEXT NOT NULL, service TEXT NOT NULL, scope TEXT NOT NULL, resource TEXT NOT NULL, caller TEXT NOT NULL, charged INTEGER NOT NULL, count INTEGER NOT NULL, PRIMARY KEY (hour_utc, service, scope, resource, caller, charged));
             CREATE TABLE outside_allowance_marks (service TEXT NOT NULL, scope TEXT NOT NULL, resource TEXT NOT NULL, reset_at TEXT NOT NULL, limit_total INTEGER NOT NULL, remaining INTEGER NOT NULL, trigger_caller TEXT NOT NULL, marked_at TEXT NOT NULL, notified_at TEXT, PRIMARY KEY (service, scope, resource, reset_at));
             CREATE TABLE read_heads (project TEXT NOT NULL, subject_kind TEXT NOT NULL, subject_key TEXT NOT NULL, head TEXT NOT NULL, observed_at TEXT NOT NULL, PRIMARY KEY (project, subject_kind, subject_key));
             CREATE TABLE review_publications (project TEXT NOT NULL, commit_id TEXT NOT NULL, destination_kind TEXT NOT NULL, pull_request INTEGER NOT NULL, verdict TEXT NOT NULL, name TEXT NOT NULL, moment TEXT NOT NULL, status_state TEXT, status_description TEXT, review_url TEXT, written_at TEXT NOT NULL, PRIMARY KEY (project, commit_id, destination_kind, pull_request));
             ALTER TABLE wakeups ADD COLUMN last_sweep_at TEXT;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mcp_logins (company, person, server, resource, subject, return_id, access_token, expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, renewing_until)
             VALUES ('acme', 'alice@example.com', 'drive', 'https://drive.example/mcp', 'sub:alice', 'ret-u', ?1, NULL, 1, NULL, 'openid', '2026-12-01T00:00:00Z', NULL, NULL)",
            params![access_token],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 55).unwrap();
    }

    #[test]
    fn plaintext_backup_inspection_reports_read_only_refuses_symlinks_and_encrypted_restore_requires_existing_key()
     {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let earlier_db = home
            .root()
            .join("backups/pre-migrate-20261201T000000Z/state/instrukt.db");
        seed_pre_v56_state_db(&earlier_db, "plain-earlier-token");
        let before_bytes = std::fs::read(&earlier_db).unwrap();

        // Read-only inspect detects earlier plaintext backup without mutating disk or creating secrets.env.
        let pending = inspect(&home, &[], None, false).unwrap();
        assert_eq!(pending.plaintext_backup_dbs, vec![earlier_db.clone()]);
        assert!(!home.secrets_file().exists());
        assert_eq!(std::fs::read(&earlier_db).unwrap(), before_bytes);

        // Symlinked backup DB is refused.
        let outside = dir.path().join("outside.db");
        std::fs::rename(&earlier_db, &outside).unwrap();
        symlink(&outside, &earlier_db).unwrap();
        let sym_err = inspect(&home, &[], None, false).err().unwrap();
        assert!(matches!(
            sym_err,
            MigrationError::Store(StoreError::Symlink { .. })
        ));
        std::fs::remove_file(&earlier_db).unwrap();
        std::fs::remove_dir_all(home.root().join("backups")).unwrap();

        // Restoring an all-enc:v1: pre-v56 live DB refuses cleanly without creating secrets.env
        // when INSTRUKT_STATE_KEY is absent.
        let key = state_db::StateCredentialKey::try_from_hex(&hex::encode([0x77; 32])).unwrap();
        let enc_access = key
            .encrypt(
                state_db::CredentialAad::McpLoginAccessToken {
                    company: "acme",
                    person: "alice@example.com",
                    server: "drive",
                },
                "restored-token",
            )
            .unwrap();
        seed_pre_v56_state_db(&home.state_db_file(), &enc_access);
        let now: Timestamp = "2026-12-09T12:00:00Z".parse().unwrap();
        let err = migrate(&home, &[], None, now).unwrap_err();
        assert!(matches!(
            err,
            MigrationError::State(state_db::StateDbError::Invalid { .. })
        ));
        assert!(
            !home.secrets_file().exists(),
            "failed encrypted restore must not generate a mismatched INSTRUKT_STATE_KEY"
        );
        assert!(
            !home.root().join("backups").exists(),
            "failed key load before backup must not create a pre-migration backup"
        );
    }
}
