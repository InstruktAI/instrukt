//! The machine-configuration migration the upgrade boundary invokes
//! (`project/instrukt/spec/feature/runner/module-installation`): which
//! machine-owned documents are older than this build, and their conversion,
//! the machine's layer first, then each company home by name. Only the
//! boundary converts a machine-owned document
//! (`project/instrukt/spec/feature/configuration/owned-files`); a
//! [`MachineMigration`] exists only as [`machine_migration`] found it.

use std::path::PathBuf;

use super::_error::ConfigError;
use super::_layer::{Converter, Layer, convert, inspect_layer};
use crate::home::{Home, Opening};
use crate::ids::ProjectSlug;

/// One machine-owned document older than this build.
#[derive(Debug, Clone)]
pub struct PendingDocument {
    pub layer: Layer,
    pub path: PathBuf,
    /// The schema version it holds.
    pub from: u64,
    /// The schema version it converts to.
    pub to: u64,
    /// Additional pre-conversion diagnostic owed on migration (e.g. retired archive preference).
    pub notice: Option<String>,
}

/// A company home whose document could not be inspected, and why; it is
/// left as found and its own commands report it.
#[derive(Debug, Clone)]
pub struct Uninspected {
    pub company: ProjectSlug,
    pub reason: String,
}

/// The machine-owned documents older than this build, in the order
/// [`MachineMigration::apply`] converts them.
#[derive(Debug)]
pub struct MachineMigration {
    documents: Vec<PendingDocument>,
    uninspected: Vec<Uninspected>,
}

/// Inspects `home`'s machine-owned documents without a lock or a write. A
/// machine layer that cannot be read is refused; a company home that cannot
/// be read is listed as uninspected.
pub fn machine_migration(home: &Home) -> Result<MachineMigration, ConfigError> {
    let reading = home.opened(Opening::Diagnostic);
    let mut documents = Vec::new();
    let mut uninspected = Vec::new();
    documents.extend(pending(&reading, Layer::Global)?);
    for (company, unreadable) in super::company_folders(&reading)? {
        let found = match unreadable {
            Some(error) => Err(error),
            None => pending(&reading, Layer::Company(company.clone())),
        };
        match found {
            Ok(document) => documents.extend(document),
            Err(error) => uninspected.push(Uninspected {
                company,
                reason: error.to_string(),
            }),
        }
    }
    Ok(MachineMigration {
        documents,
        uninspected,
    })
}

/// `layer`'s document when it is older than this build.
fn pending(home: &Home, layer: Layer) -> Result<Option<PendingDocument>, ConfigError> {
    let view = inspect_layer(home, &layer)?;
    Ok(match (view.migration, view.schema_version) {
        (Some(_), Some(from)) => Some(PendingDocument {
            to: layer.kind().current_schema_version(),
            layer,
            path: view.path,
            from,
            notice: view.retention_notice,
        }),
        _ => None,
    })
}

impl MachineMigration {
    pub fn documents(&self) -> &[PendingDocument] {
        &self.documents
    }

    pub fn uninspected(&self) -> &[Uninspected] {
        &self.uninspected
    }

    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }

    /// Converts each pending document under its own lock, calling
    /// `converted` after each. A failure stops at that document, the source
    /// left as found; those before it stay converted.
    pub fn apply(
        &self,
        home: &Home,
        mut converted: impl FnMut(&PendingDocument),
    ) -> Result<(), ConfigError> {
        for document in &self.documents {
            convert(home, &document.layer, Converter::UpgradeBoundary)?;
            converted(document);
        }
        Ok(())
    }
}
