//! Company inputs to the state upgrade, proposal conversion and post-success cleanup.

use std::path::PathBuf;

use instrukt_core::{fsx, home::Home};
use instrukt_runner::installation::{
    BackupTargets, MigrationError, MigrationFindings, MigrationParticipant, ReadBack,
};
use instrukt_runner::interfaces::{CompanyPorts, LegacyProposalStore};

use super::read_back::legacy_store_path;

struct CompanyMigration<'a> {
    ports: Option<&'a dyn CompanyPorts>,
    proposals: Vec<LegacyProposalStore>,
    connector: Option<PathBuf>,
}

/// The connector can be an input even when no proposal needs conversion.
pub fn company_migration<'a>(
    home: &Home,
    ports: Option<&'a dyn CompanyPorts>,
    read_back: ReadBack,
) -> Result<Box<dyn MigrationParticipant + 'a>, MigrationError> {
    let proposals = match ports {
        Some(company) => company.pending_legacy_proposal_stores(home)?,
        None => Vec::new(),
    };
    Ok(Box::new(CompanyMigration {
        ports,
        proposals,
        connector: (read_back == ReadBack::Required).then(|| legacy_store_path(home)),
    }))
}

impl MigrationParticipant for CompanyMigration<'_> {
    fn has_live_work(&self) -> bool {
        !self.proposals.is_empty()
    }

    fn pending_findings(&self, report: &mut MigrationFindings<'_>) {
        for legacy in &self.proposals {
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
    }

    fn backup_targets(&self, targets: &mut BackupTargets) {
        if let Some(path) = &self.connector {
            targets
                .inputs
                .push(("the connector read-back store", path.clone()));
        }
        targets
            .databases
            .extend(self.proposals.iter().filter_map(|legacy| {
                legacy
                    .db_path
                    .clone()
                    .map(|path| ("the knowledge-proposal store", path))
            }));
    }

    fn migrate(&self, home: &Home, completed: &mut Vec<String>) -> Result<(), MigrationError> {
        if let Some(company_ports) = self.ports {
            for legacy in &self.proposals {
                let migrated =
                    company_ports.migrate_legacy_proposal_store(home, &legacy.company)?;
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

        Ok(())
    }

    fn cleanup(&self, home: &Home, notices: &mut Vec<String>) {
        let state = home.state_dir();
        let connector = legacy_store_path(home);
        for path in [
            state.join("company-replies.db"),
            state.join("company-replies.db-wal"),
            state.join("company-replies.db-shm"),
            state.join("company-replies.db-journal"),
            state.join("company-replies.lock"),
            connector.clone(),
            connector.with_extension("sqlite-wal"),
            connector.with_extension("sqlite-shm"),
            connector.with_extension("sqlite-journal"),
        ] {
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
    }
}
