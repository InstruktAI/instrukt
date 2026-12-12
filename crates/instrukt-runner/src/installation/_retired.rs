//! Strict retirement of runner satellite stores, including orphan sidecars.

use std::path::PathBuf;

use instrukt_core::{fsx, home::Home, state_db};

use super::{BackupStep, BackupTargets, MigrationError, MigrationFindings, MigrationParticipant};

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

pub(super) struct Retired(Vec<RetiredRunnerStore>);

impl Retired {
    pub(super) fn inspect(home: &Home) -> Result<Self, MigrationError> {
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
        Ok(Self(found))
    }
}

impl MigrationParticipant for Retired {
    fn has_live_work(&self) -> bool {
        !self.0.is_empty()
    }

    fn pending_findings(&self, report: &mut MigrationFindings<'_>) {
        for retired in &self.0 {
            let display_path = retired.db_path.as_ref().unwrap_or(&retired.files[0]);
            report.finding(
                format!("{} ({})", retired.name, display_path.display()),
                "retired satellite store left behind by an earlier release; run `instrukt install` to back it up and remove it",
            );
        }
    }

    fn backup_targets(&self, targets: &mut BackupTargets) {
        targets.databases.extend(
            self.0
                .iter()
                .filter_map(|retired| retired.db_path.clone().map(|path| (retired.name, path))),
        );
    }

    fn migrate(&self, _home: &Home, completed: &mut Vec<String>) -> Result<(), MigrationError> {
        for retired in &self.0 {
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

        Ok(())
    }
}
