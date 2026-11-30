//! Machine-configuration migration at the install/restore upgrade boundary
//! (`project/instrukt/spec/domain/configuration`): which machine-owned
//! documents owe a conversion, and the one order configuration converts them
//! in. The boundary's coordinator asks for the pending set and applies it;
//! it never sequences the documents itself.

use std::path::PathBuf;

use super::{Agents, AgentsMigration, ConfigError, Layer};
use crate::home::Home;
use crate::ids::ProjectSlug;

/// A machine-owned configuration document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineDocument {
    /// `agents.yaml`, with the migration it owes.
    Agents(AgentsMigration),
    /// The global layer `instrukt.yaml`.
    Global,
    /// A company's layer (and its legacy document, converted with it).
    Company(ProjectSlug),
}

/// One machine-owned document that owes a conversion.
#[derive(Debug, Clone)]
pub struct PendingDocument {
    pub document: MachineDocument,
    pub path: PathBuf,
    /// The schema version it holds, when it records one.
    pub from: Option<u64>,
    /// The schema version it is converted to; `None` for a removal.
    pub to: Option<u64>,
    /// What the conversion does, for an inspection to report.
    pub notice: String,
}

/// A company whose configuration could not be inspected, and why. It is
/// left as found; its own commands report its problem.
#[derive(Debug, Clone)]
pub struct Uninspected {
    pub company: ProjectSlug,
    pub reason: String,
}

/// Every machine-owned document owing a conversion, in the order
/// [`MachineMigration::apply`] converts them.
#[derive(Debug, Clone, Default)]
pub struct MachineMigration {
    pub pending: Vec<PendingDocument>,
    pub uninspected: Vec<Uninspected>,
}

/// Inspects `home`'s machine-owned configuration without taking a lock or
/// writing anything. `agents.yaml` comes first: removing an unedited copy
/// of shipped defaults must precede the global layer's conversion, which
/// carries a legacy selection into `agents.yaml` only when that file is
/// absent. Companies follow, by name.
pub fn machine_migration(home: &Home) -> Result<MachineMigration, ConfigError> {
    let inspection = home.for_inspection();
    let mut migration = MachineMigration::default();
    if let Some(kind) = Agents::pending_migration(&inspection)? {
        let (from, to) = match &kind {
            AgentsMigration::RemoveDefaultsCopy => (None, None),
            AgentsMigration::Convert { from, to } => (Some(*from), Some(*to)),
        };
        migration.pending.push(PendingDocument {
            notice: Agents::inspection_notice(&inspection)?.unwrap_or_default(),
            document: MachineDocument::Agents(kind),
            path: home.agents_file(),
            from,
            to,
        });
    }
    let global = super::inspect_layer(&inspection, &Layer::Global)?;
    if let Some(notice) = global.migration {
        migration.pending.push(PendingDocument {
            document: MachineDocument::Global,
            path: global.path,
            from: global.schema_version,
            to: Some(super::GLOBAL_SCHEMA_VERSION),
            notice,
        });
    }
    for (company, unreadable) in super::company_folders(&inspection)? {
        let inspected = match unreadable {
            Some(error) => Err(error),
            None => super::inspect_layer(&inspection, &Layer::Company(company.clone())),
        };
        match inspected {
            Ok(view) => {
                if let Some(notice) = view.migration {
                    migration.pending.push(PendingDocument {
                        document: MachineDocument::Company(company),
                        path: view.path,
                        from: view.schema_version,
                        to: Some(super::COMPANY_SCHEMA_VERSION),
                        notice,
                    });
                }
            }
            Err(error) => migration.uninspected.push(Uninspected {
                company,
                reason: error.to_string(),
            }),
        }
    }
    Ok(migration)
}

impl MachineMigration {
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Converts every pending document, each under its own lock, in the
    /// order [`machine_migration`] lists them, calling `converted` after
    /// each one. A failure stops at that document; those before it stay
    /// converted.
    pub fn apply(
        &self,
        home: &Home,
        mut converted: impl FnMut(&PendingDocument),
    ) -> Result<(), ConfigError> {
        for pending in &self.pending {
            // What each conversion found is already in `pending`.
            match &pending.document {
                MachineDocument::Agents(_) => {
                    Agents::migrate_file(home)?;
                }
                MachineDocument::Global => {
                    super::migrate(home, &Layer::Global)?;
                }
                MachineDocument::Company(name) => {
                    super::migrate(home, &Layer::Company(name.clone()))?;
                }
            }
            converted(pending);
        }
        Ok(())
    }
}
