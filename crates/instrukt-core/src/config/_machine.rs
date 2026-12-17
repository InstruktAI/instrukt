//! The machine-configuration migration the upgrade boundary invokes
//! (`project/instrukt/spec/feature/runner/module-installation`): whether the
//! machine-owned documents are older than this build, and their conversion.
//! Only the upgrade boundary converts a machine-owned document
//! (`project/instrukt/spec/feature/configuration/owned-files`); committed
//! repository documents (`instrukt.yaml` and `company.yaml`) never mutate at
//! the upgrade boundary. A [`MachineMigration`] exists only as
//! [`machine_migration`] found it.

use std::path::PathBuf;

use super::_error::ConfigError;
use super::_layer::{Converter, Layer, convert, inspect_layer};
use crate::home::{Home, Opening};

#[derive(Debug, Clone)]
enum Source {
    Layer(Layer),
    Agents(super::Revision),
}

/// One machine-owned document older than this build.
#[derive(Debug, Clone)]
pub struct PendingDocument {
    source: Source,
    pub path: PathBuf,
    /// The schema version it holds.
    pub from: u64,
    /// The schema version it converts to.
    pub to: u64,
    /// Additional pre-conversion diagnostic owed on migration (e.g. retired archive preference).
    pub notice: Option<String>,
}

/// The machine-owned documents older than this build, in the order
/// [`MachineMigration::apply`] converts them.
#[derive(Debug)]
pub struct MachineMigration {
    documents: Vec<PendingDocument>,
}

/// Inspects `home`'s machine-owned configuration without a lock or a write. A
/// global layer that cannot be read is refused; committed company documents
/// are never inspected or rewritten at the upgrade boundary.
pub fn machine_migration(home: &Home) -> Result<MachineMigration, ConfigError> {
    let reading = home.opened(Opening::Diagnostic);
    let mut documents = Vec::new();
    documents.extend(pending(&reading, Layer::Global)?);
    if let Some(revision) = super::_agents_file::pending(&reading)? {
        documents.push(PendingDocument {
            source: Source::Agents(revision),
            path: home.agents_file(),
            from: super::_agents_v4::VERSION,
            to: super::_agents::VERSION,
            notice: Some("model choices now live on roles and the default".into()),
        });
    }
    Ok(MachineMigration { documents })
}

/// `layer`'s document when it is older than this build.
fn pending(home: &Home, layer: Layer) -> Result<Option<PendingDocument>, ConfigError> {
    let view = inspect_layer(home, &layer)?;
    Ok(match (view.migration, view.schema_version) {
        (Some(_), Some(from)) => Some(PendingDocument {
            to: layer.kind().current_schema_version(),
            source: Source::Layer(layer),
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
            match &document.source {
                Source::Layer(layer) => {
                    convert(home, layer, Converter::UpgradeBoundary)?;
                }
                Source::Agents(revision) => super::_agents_file::upgrade(home, revision)?,
            }
            converted(document);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{COMPANY_DOCUMENT, GLOBAL_SCHEMA_VERSION};
    use crate::ids::ProjectSlug;

    #[test]
    fn machine_migration_excludes_older_committed_company_documents() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(
            home.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"),
        )
        .unwrap();
        let company = ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        let v7 = "schema_version: 7\ncompany: acme\n";
        let company_doc = company_dir.join(COMPANY_DOCUMENT);
        std::fs::write(&company_doc, v7).unwrap();

        let pending = machine_migration(&home).unwrap();
        assert!(pending.is_empty());
        pending.apply(&home, |_| {}).unwrap();
        assert_eq!(std::fs::read_to_string(&company_doc).unwrap(), v7);
    }
}
