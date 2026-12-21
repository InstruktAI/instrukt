//! Admission, backup protection and progress for the active SQLite stores.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use instrukt_core::home::{Home, StoreAccess};
use instrukt_core::state_db::{
    self, CredentialInventory, StateCredentialKey, Store, StoreDb, StoreError, WriterLock,
};

use super::{
    BackupStep, BackupTargets, MigrationError, MigrationFindings, MigrationParticipant, UnsafePath,
};

/// First state database schema that encrypts stored credentials at rest.
const CREDENTIAL_SCHEMA: u32 = 56;

pub(super) struct Stores {
    pending: Vec<(Store, u32, u32)>,
    pub(super) refused: Vec<StoreError>,
    primary: Store,
    key: Option<StateCredentialKey>,
}

impl Stores {
    /// Recover interrupted writes only on the writing path. Collect all
    /// version and rollback refusals for the read-only report.
    pub(super) fn inspect(
        home: &Home,
        modules: &[Store],
        recover: bool,
    ) -> Result<Self, MigrationError> {
        let primary = Store::state(home);
        let mut seen = BTreeSet::new();
        let stores = [
            primary.clone(),
            crate::history::store(home),
            crate::jailed::helpdesk_store(home),
        ]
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
            pending,
            refused,
            primary,
            key: None,
        })
    }

    pub(super) fn prepare(
        &mut self,
        home: &Home,
        earlier: &EarlierCopies,
    ) -> Result<(), MigrationError> {
        self.key = if earlier.inventory.has_envelopes() {
            Some(StateCredentialKey::load(home)?)
        } else if earlier.inventory.has_plaintext() {
            Some(StateCredentialKey::ensure(home)?)
        } else {
            None
        };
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

impl MigrationParticipant for Stores {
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
        // When upgrading state/instrukt.db across the v68 helpdesk split, also
        // back up state/helpdesk.db if it already exists before copying rows.
        if self.pending.iter().any(|(store, found, _)| {
            store.file == self.primary.file
                && *found < crate::jailed::STATE_DB_HELPDESK_SPLIT_VERSION
        }) {
            let helpdesk_path = self
                .primary
                .file
                .parent()
                .map(|dir| dir.join("helpdesk.db"));
            if let Some(path) = helpdesk_path {
                targets.databases.push(("the helpdesk store", path));
            }
        }
    }

    fn migrate(&self, home: &Home, completed: &mut Vec<String>) -> Result<(), MigrationError> {
        for (store, found, known) in &self.pending {
            let migrated = if store.file == home.history_db_file() {
                crate::history::migrate(home).map_err(MigrationError::from)
            } else if store.file == home.state_db_file()
                && *found < crate::jailed::STATE_DB_HELPDESK_SPLIT_VERSION
            {
                // Hold the re-entrant writer lock across copy → verify → drop
                // (lock order: writer.lock → helpdesk.lock) so no jailed rows
                // can be written between copying to state/helpdesk.db and v68
                // dropping the legacy tables.
                let _writer_lock = WriterLock::acquire(home).map_err(MigrationError::from)?;
                let copied = crate::jailed::copy_legacy_jailed_rows_from_state_db(home)
                    .map_err(MigrationError::from)?;
                if copied > 0 {
                    completed.push(format!(
                        "copied {copied} jailed help-desk record(s) into {}",
                        home.helpdesk_db_file().display()
                    ));
                }
                match StoreDb::open_migrating(store) {
                    Ok(mut db) if copied > 0 => {
                        // Wipe dropped visitor rows from state/instrukt.db
                        // freelist and WAL pages under the already-held writer
                        // lock so personal data does not linger after v68.
                        db.reclaim_and_truncate()
                            .map(|_| ())
                            .map_err(MigrationError::from)
                    }
                    Ok(_) => Ok(()),
                    Err(error) => Err(MigrationError::from(error)),
                }
            } else {
                StoreDb::open_migrating(store)
                    .map(drop)
                    .map_err(MigrationError::from)
            };
            let record_progress = |completed: &mut Vec<String>, reached| {
                completed.push(migrated_store(store, *found, reached));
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
                format!("holds plaintext stored credentials from a pre-schema-{CREDENTIAL_SCHEMA} release; run `instrukt install` to encrypt them in place"),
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
