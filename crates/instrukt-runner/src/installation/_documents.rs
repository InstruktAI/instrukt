//! Machine configuration and workspace envelope upgrades.

use std::path::PathBuf;

use instrukt_core::config::{self, MachineMigration, PendingDocument};
use instrukt_core::home::Home;
use instrukt_core::workspace::{self, EnvelopeMigration};

use super::{BackupTargets, MigrationError, MigrationFindings, MigrationParticipant};

pub(super) fn machine_files(home: &Home) -> [PathBuf; 3] {
    [
        home.global_config(),
        home.agents_file(),
        home.agents_deployment_file(),
    ]
}

pub(super) struct Configuration {
    machine_files: [PathBuf; 3],
    pending: MachineMigration,
}

impl Configuration {
    pub(super) fn inspect(home: &Home) -> Result<Self, MigrationError> {
        Ok(Self {
            machine_files: machine_files(home),
            pending: config::machine_migration(home)?,
        })
    }
}

impl MigrationParticipant for Configuration {
    fn has_live_work(&self) -> bool {
        !self.pending.is_empty()
    }

    fn pending_findings(&self, report: &mut MigrationFindings<'_>) {
        for document in self.pending.documents() {
            report.finding(
                format!("configuration {}", document.path.display()),
                format!(
                    "schema_version {} is older than this build's {}; run `instrukt install` to back it up and migrate it",
                    document.from, document.to
                ),
            );
        }
    }

    fn backup_targets(&self, targets: &mut BackupTargets) {
        // Preserve the entire machine configuration even on a store-only upgrade.
        targets.documents.extend(self.machine_files.iter().cloned());
        targets.documents.extend(
            self.pending
                .documents()
                .iter()
                .map(|document| document.path.clone()),
        );
    }

    fn migrate(&self, home: &Home, completed: &mut Vec<String>) -> Result<(), MigrationError> {
        Ok(self
            .pending
            .apply(home, |document| completed.push(converted(document)))?)
    }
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

impl MigrationParticipant for EnvelopeMigration {
    fn has_live_work(&self) -> bool {
        !self.paths.is_empty()
    }

    fn pending_findings(&self, report: &mut MigrationFindings<'_>) {
        for path in &self.paths {
            report.finding(
                format!("workspace envelope ({})", path.display()),
                format!("schema_version {} is older than this build's {}; run `instrukt install` to back it up and migrate it", self.from, self.to),
            );
        }
    }

    fn backup_targets(&self, targets: &mut BackupTargets) {
        targets.documents.extend(self.paths.iter().cloned());
    }

    fn migrate(&self, home: &Home, completed: &mut Vec<String>) -> Result<(), MigrationError> {
        if self.has_live_work() {
            for path in workspace::migrate_v1_envelopes(home)? {
                tracing::info!(
                    event = "live_home_migrated",
                    target = "workspace",
                    path = %path.display(),
                    from = self.from,
                    to = self.to,
                    "a workspace envelope moved to schema version {}", self.to
                );
                completed.push(format!(
                    "migrated workspace envelope {} from schema_version {} to {}",
                    path.display(),
                    self.from,
                    self.to
                ));
            }
        }
        Ok(())
    }
}
