//! Inspected home migrations. Declarations are cloneable, inspected work
//! and the credentials prepared for a writing invocation stay local.

use std::path::{Path, PathBuf};

use instrukt_core::config;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::state_db::{self, Store, StoreError};
use instrukt_core::workspace::EnvelopeMigration;

use super::_documents::Configuration;
use super::_retired::Retired;
use super::_stores::{EarlierCopies, Stores};
use super::Report;
use crate::interfaces::CompanyPorts;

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

/// The inputs work needs from company before the state writer opens.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReadBack {
    Required,
    Unneeded,
}

type ReviewSource = fn(&Home) -> Result<Box<dyn MigrationParticipant>, MigrationError>;
type CompanySource = fn(&Home, ReadBack) -> Result<Box<dyn MigrationParticipant>, MigrationError>;

/// Declarations from outside runner. A context that is absent supplies no factory.
#[derive(Clone, Default)]
pub struct MigrationSources {
    pub stores: Vec<Store>,
    pub review: Option<ReviewSource>,
    pub company: Option<CompanySource>,
}

/// A participant contributes findings without access to the rest of the report.
pub struct MigrationFindings<'a>(&'a mut Report);

impl MigrationFindings<'_> {
    pub fn finding(&mut self, resource: impl std::fmt::Display, detail: impl std::fmt::Display) {
        self.0.finding(resource, detail);
    }
}

/// Documents are copied first. Shared inputs precede the remaining databases.
#[derive(Default)]
pub struct BackupTargets {
    pub documents: Vec<PathBuf>,
    pub inputs: Vec<(&'static str, PathBuf)>,
    pub databases: Vec<(&'static str, PathBuf)>,
}

/// One owner's inspected work. Only migration and success cleanup may
/// change live resources. Append progress as each operation commits.
pub trait MigrationParticipant {
    fn has_live_work(&self) -> bool;
    fn pending_findings(&self, report: &mut MigrationFindings<'_>);
    fn backup_targets(&self, targets: &mut BackupTargets);
    /// Pre-reads legacy connector read-back watermarks after backup and before
    /// the state writer opens, when a v51 state migration needs them.
    fn legacy_read_back_watermarks(
        &self,
        _home: &Home,
    ) -> Result<std::collections::BTreeMap<(String, String), i64>, MigrationError> {
        Ok(std::collections::BTreeMap::new())
    }
    fn migrate(&self, home: &Home, completed: &mut Vec<String>) -> Result<(), MigrationError>;
    fn cleanup(&self, _home: &Home, _notices: &mut Vec<String>) {}
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Work {
    None,
    EarlierCopies,
    Live,
}

pub(super) struct Inspected<'a> {
    configuration: Configuration,
    stores: Stores<'a>,
    review: Option<Box<dyn MigrationParticipant>>,
    retired: Retired,
    company: Option<Box<dyn MigrationParticipant>>,
    earlier: EarlierCopies,
    workspaces: EnvelopeMigration,
}

impl MigrationSources {
    /// Caller holds the installation lock, including across live restore.
    pub(crate) fn migrate(
        &self,
        home: &Home,
        ports: Option<&dyn CompanyPorts>,
        now: jiff::Timestamp,
    ) -> Result<super::Upgraded, MigrationError> {
        super::_upgrade::migrate(home, self.inspect(home, ports, true)?, now)
    }

    pub(super) fn inspect<'a>(
        &self,
        home: &Home,
        ports: Option<&'a dyn CompanyPorts>,
        recover: bool,
    ) -> Result<Inspected<'a>, MigrationError> {
        let configuration = Configuration::inspect(home)?;
        let stores = Stores::inspect(home, &self.stores, ports, recover)?;
        let review = self.review.map(|inspect| inspect(home)).transpose()?;
        let retired = Retired::inspect(home)?;
        let company = self
            .company
            .map(|inspect| inspect(home, stores.read_back()))
            .transpose()?;
        Ok(Inspected {
            configuration,
            stores,
            review,
            retired,
            company,
            earlier: EarlierCopies::inspect(home)?,
            workspaces: EnvelopeMigration::inspect(home)?,
        })
    }
}

impl Inspected<'_> {
    // The same inventory order feeds inspection and backup. Document
    // and shared-input targets are copied before ordinary database targets.
    fn inventory(&self) -> impl Iterator<Item = &dyn MigrationParticipant> {
        [
            Some(&self.configuration as &dyn MigrationParticipant),
            Some(&self.stores),
            self.review.as_deref(),
            Some(&self.retired),
            self.company.as_deref(),
        ]
        .into_iter()
        .flatten()
    }

    pub(super) fn findings(&self, report: &mut Report) {
        let report = &mut MigrationFindings(report);
        for owner in self.inventory() {
            owner.pending_findings(report);
        }
        self.earlier.pending_findings(report);
        self.workspaces.pending_findings(report);
        for error in &self.stores.refused {
            report.finding("store", error);
        }
    }

    fn migration_order(&self) -> impl Iterator<Item = &dyn MigrationParticipant> {
        [
            Some(&self.stores as &dyn MigrationParticipant),
            self.review.as_deref(),
            self.company.as_deref(),
            Some(&self.retired),
            Some(&self.configuration),
            Some(&self.workspaces),
        ]
        .into_iter()
        .flatten()
    }

    pub(super) fn has_earlier_copies(&self) -> bool {
        !self.earlier.is_empty()
    }

    pub(super) fn prepare(&mut self, home: &Home) -> Result<Work, MigrationError> {
        if let Some(error) = self.stores.refused.pop() {
            return Err(error.into());
        }
        let work = if self.migration_order().any(|owner| owner.has_live_work()) {
            Work::Live
        } else if self.earlier.is_empty() {
            return Ok(Work::None);
        } else {
            Work::EarlierCopies
        };
        self.stores.prepare(home, &self.earlier)?;
        Ok(work)
    }

    pub(super) fn targets(&self) -> BackupTargets {
        let mut targets = BackupTargets::default();
        for owner in self.inventory() {
            owner.backup_targets(&mut targets);
        }
        self.workspaces.backup_targets(&mut targets);
        targets
    }

    pub(super) fn protect(&self, source: &Path, destination: &Path) -> Result<(), MigrationError> {
        self.stores.protect(source, destination)
    }

    pub(super) fn migrate(
        &mut self,
        home: &Home,
        completed: &mut Vec<String>,
    ) -> Result<(), MigrationError> {
        if self.stores.read_back() == ReadBack::Required
            && let Some(company) = self.company.as_deref()
        {
            self.stores
                .set_legacy_read_back_watermarks(company.legacy_read_back_watermarks(home)?);
        }
        for owner in self.migration_order() {
            owner.migrate(home, completed)?;
        }
        self.stores.repair(&self.earlier, completed)
    }

    pub(super) fn cleanup(&self, home: &Home, notices: &mut Vec<String>) {
        for owner in self.migration_order() {
            owner.cleanup(home, notices);
        }
    }
}
