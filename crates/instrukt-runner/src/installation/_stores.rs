//! Admission, backup protection and progress for the active SQLite stores.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use instrukt_core::home::{Home, StoreAccess};
use instrukt_core::state_db::{
    self, CredentialInventory, StateCredentialKey, StateUpgrade, Store, StoreDb, StoreError,
};

use super::{
    BackupStep, BackupTargets, MigrationError, MigrationFindings, MigrationParticipant, ReadBack,
    UnsafePath,
};
use crate::interfaces::CompanyPorts;

pub(super) struct Stores<'a> {
    pending: Vec<(Store, u32, u32)>,
    pub(super) refused: Vec<StoreError>,
    primary: Store,
    state: Option<StateUpgrade>,
    company: Option<&'a dyn CompanyPorts>,
    legacy_read_back_watermarks: BTreeMap<(String, String), i64>,
    live: CredentialInventory,
    key: Option<StateCredentialKey>,
}

impl<'a> Stores<'a> {
    /// Recover interrupted writes only on the writing path. Collect all
    /// version and rollback refusals for the read-only report.
    pub(super) fn inspect(
        home: &Home,
        modules: &[Store],
        company: Option<&'a dyn CompanyPorts>,
        recover: bool,
    ) -> Result<Self, MigrationError> {
        let primary = Store::state(home);
        let mut seen = BTreeSet::new();
        let stores = [primary.clone(), crate::history::store(home)]
            .into_iter()
            .chain(modules.iter().cloned())
            .filter(|store| seen.insert(store.file.clone()));
        let mut pending = Vec::new();
        let mut refused = Vec::new();
        for store in stores {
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

        Ok(Self {
            state: pending
                .iter()
                .find(|(store, _, _)| store.file == primary.file)
                .map(|(_, found, known)| StateUpgrade::new(*found, *known)),
            pending,
            refused,
            primary,
            company,
            legacy_read_back_watermarks: BTreeMap::new(),
            live: CredentialInventory::default(),
            key: None,
        })
    }

    pub(super) fn set_legacy_read_back_watermarks(
        &mut self,
        watermarks: BTreeMap<(String, String), i64>,
    ) {
        self.legacy_read_back_watermarks = watermarks;
    }

    pub(super) fn read_back(&self) -> ReadBack {
        if self.state.is_some_and(StateUpgrade::needs_read_back) {
            ReadBack::Required
        } else {
            ReadBack::Unneeded
        }
    }

    pub(super) fn prepare(
        &mut self,
        home: &Home,
        earlier: &EarlierCopies,
    ) -> Result<(), MigrationError> {
        if self.state.is_some_and(StateUpgrade::needs_credentials)
            && let Some(conn) = self.primary.read_as_found(StoreAccess::RecoverRollback)?
        {
            self.live = state_db::inspect_stored_credentials(&conn, &self.primary.file)?;
        }
        self.key = StateUpgrade::credential_key(home, self.live, earlier.inventory)?;
        Ok(())
    }

    pub(super) fn protect(&self, source: &Path, destination: &Path) -> Result<(), MigrationError> {
        if source == self.primary.file && self.live.has_plaintext() {
            state_db::encrypt_stored_credentials_in_backup(
                destination,
                self.required_key(destination)?,
            )?;
        }
        Ok(())
    }

    fn required_key(&self, path: &Path) -> Result<&StateCredentialKey, state_db::StateDbError> {
        self.key.as_ref().ok_or_else(|| {
            state_db::StateDbError::invalid(
                path,
                format!(
                    "encrypting pre-migration backup requires {} in machine-local secrets.env",
                    state_db::STATE_KEY_SECRET
                ),
            )
        })
    }

    pub(super) fn repair(
        &self,
        earlier: &EarlierCopies,
        completed: &mut Vec<String>,
    ) -> Result<(), MigrationError> {
        for backup_db in &earlier.paths {
            let key = self.required_key(backup_db)?;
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
}

impl MigrationParticipant for Stores<'_> {
    fn has_live_work(&self) -> bool {
        !self.pending.is_empty()
    }

    fn pending_findings(&self, report: &mut MigrationFindings<'_>) {
        for (store, found, known) in &self.pending {
            report.finding(
                format!("{} ({})", store.name, store.file.display()),
                format!(
                    "schema version {found} is older than this build's {known}; run `instrukt install` to back it up and migrate it"
                ),
            );
        }
    }

    fn backup_targets(&self, targets: &mut BackupTargets) {
        targets
            .inputs
            .push((self.primary.name, self.primary.file.clone()));
        targets.databases.extend(
            self.pending
                .iter()
                .map(|(store, _, _)| (store.name, store.file.clone())),
        );
    }

    fn migrate(&self, home: &Home, completed: &mut Vec<String>) -> Result<(), MigrationError> {
        let company = self.company;
        for (store, found, known) in &self.pending {
            let migrated = if store.file == home.history_db_file() {
                crate::history::migrate(home).map_err(MigrationError::from)
            } else if store.file == self.primary.file
                && let Some(state) = self.state
            {
                let legacy_read_back_watermarks = if state.needs_read_back() {
                    self.legacy_read_back_watermarks.clone()
                } else {
                    BTreeMap::new()
                };
                let packet_ref_cb = |source: &str, boundary: &str| {
                    company.and_then(|c| c.packet_ref(source, boundary))
                };
                state
                    .migrate(
                        store,
                        legacy_read_back_watermarks,
                        &packet_ref_cb,
                        self.key.as_ref(),
                        self.live,
                    )
                    .map_err(MigrationError::from)
            } else {
                StoreDb::open_migrating(store)
                    .map(drop)
                    .map_err(MigrationError::from)
            };
            let record_progress = |completed: &mut Vec<String>, reached| {
                completed.push(migrated_store(store, *found, reached));
                if store.file == self.primary.file
                    && let Some(notice) = StateUpgrade::new(*found, reached).completion_notice()
                {
                    completed.push(notice.into());
                }
            };
            if let Err(error) = migrated {
                // Each migration commits on its own: report the ones that did.
                match store.stored_schema() {
                    Ok(Some(reached)) if reached > *found => {
                        record_progress(completed, reached);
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
            record_progress(completed, *known);
        }

        Ok(())
    }
}

/// Opens `store` through SQLite, which rolls back the journal an
/// interrupted write left; its version is read again afterwards.
fn recover_journal(store: &Store) -> Result<(), MigrationError> {
    match store.read_as_found(StoreAccess::RecoverRollback) {
        Ok(_) | Err(StoreError::Newer { .. } | StoreError::Older { .. }) => Ok(()),
        Err(error) => Err(error.into()),
    }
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

#[derive(Default)]
pub(super) struct EarlierCopies {
    paths: Vec<PathBuf>,
    inventory: CredentialInventory,
}

impl EarlierCopies {
    pub(super) fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub(super) fn pending_findings(&self, report: &mut MigrationFindings<'_>) {
        for path in &self.paths {
            report.finding(
                format!("pre-migration backup ({})", path.display()),
                format!("holds plaintext stored credentials from a pre-schema-{} release; run `instrukt install` to encrypt them in place", StateUpgrade::CREDENTIAL_SCHEMA),
            );
        }
    }

    pub(super) fn inspect(home: &Home) -> Result<Self, MigrationError> {
        let backups_root = home.root().join("backups");
        if !inspect_dir(&backups_root, true)? {
            return Ok(Self::default());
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

        let mut found = Self::default();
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
                    found.inventory.plaintext_values += inventory.plaintext_values;
                    found.inventory.envelope_values += inventory.envelope_values;
                    found.paths.push(db_path);
                }
            }
        }
        Ok(found)
    }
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
