//! The configuration context: `instrukt.yaml` in a global and a project
//! layer (`docs/project/spec/domain/configuration.md`).
//!
//! One capability: answer, validate, migrate and safely change layered
//! configuration. Readers take a [`Configuration`] (the effective
//! configuration, or the global layer alone) and read keys by dotted path
//! with interpolation, or through typed accessors. Writers address one
//! [`Layer`]: [`init`], [`migrate`], [`patch`] against a [`revision`], and
//! [`validate`].

mod _admitted;
mod _agents;
mod _agents_file;
mod _autostart;
mod _backup;
mod _capabilities;
mod _channel;
mod _company;
mod _company_document;
mod _connectors;
mod _edit;
mod _effective;
mod _error;
mod _features;
mod _generation;
mod _github_org;
mod _identity;
mod _interpolate;
mod _layer;
mod _llm;
mod _machine;
mod _mcp;
mod _merge;
mod _migrate;
mod _module;
mod _nats;
mod _regenerable;
mod _render;
mod _review;
mod _root;
mod _runtime;
mod _schema;
mod _secrets;
mod _skill_values;
mod _thread_retention;
mod _validate;
mod _webhooks;

use std::path::{Path, PathBuf};

pub use _agents::{
    AgentPreference, AgentSelection, Agents, COMPANY_AGENT_ROLE, Effort, HarnessKind, Profile,
    RETIRED_ORCHESTRATOR_ROLES, RoleSelection, SHIPPED_AGENTS, TODO_ORCHESTRATOR_ROLE,
    current_role,
};
pub use _agents_file::{agents_revision, agents_value, patch_agents};

pub use _admitted::{
    AdmissionError, Admitted, AdmittedCompany, AdmittedProject, AdmittedSecrets, Candidate,
    Current, Offer, serve, served,
};
pub use _autostart::{AutostartConfig, AutostartPhase, AutostartPhaseConfig};
pub use _backup::{
    BACKUP_KEY, BackupAdmission, BackupConfig, BackupTime, DEFAULT_BACKUP_KEEP,
    DEFAULT_BACKUP_TIME, inspect_global_backup, withholds_backup,
};
pub use _capabilities::{
    CompanyCapabilities, CompanyCapabilitiesFinding, ProjectedConnector, ProjectedPerson,
    ProjectedService, committed_company_capabilities,
};
pub use _channel::{CHANNEL_KEY, ReleaseChannel};
pub use _company::{Member, Members};
pub use _company_document::{COMPANY_DOCUMENT, write_company_settings};
pub use _connectors::{
    ConnectorAdmit, DeclaredConnector, SessionScope, connector_declaration,
    install_connector_declarations,
};
pub use _effective::{BoardRef, Configuration, Notify, OfflineDefaults, Tier, WatchedRef};
pub use _error::{ConfigError, Finding, FindingKind, Findings};
pub use _features::{Feature, Unavailable, availability as feature_availability};
pub use _generation::{
    CreationFlag, Generation, GenerationFacts, GenerationRefusal, GenerationRequest, admit_home,
    company_overview_source, company_repository, decide as decide_generation, skeleton_layer,
    write_skeleton,
};
pub use _github_org::{GITHUB_ORG_KEY, admit_github_org};
pub use _identity::{
    COMPANY_NAME_KEY, CatalogOwner, CatalogOwnerFinding, CompanyIdentity, CompanyName,
    CompanyNameError, IdentityFinding, catalog_owner, company_identity,
    company_key_from_repository,
};
pub use _layer::{
    CONFIG_FILE_NAME, InitOutcome, Layer, LayerInspection, MigrationOutcome, Revision,
    bring_current, converted_company_document, converted_project_layer, document_lock_path, init,
    inspect_layer, migrate, parse_patch, patch, review_switch, review_target, revision,
    unloadable_machine_layer,
};
pub use _llm::{
    DEFAULT_LLM_TIMEOUT_SECS, LLM_KEY, LLM_SCREENING_KEY, LlmAdmission, LlmEndpointConfig,
    MAX_LLM_TIMEOUT_SECS, MIN_LLM_TIMEOUT_SECS, inspect_global_screening, validate_todos_screening,
    withholds_llm, withholds_todos,
};
pub use _machine::{MachineMigration, PendingDocument, machine_migration};
pub use _mcp::{
    McpClient, McpServer, McpSignIn, SignInClient, SignInIdentity, SpeakerLogin,
    admitted_address as mcp_address_admitted,
};
pub use _module::Module;
pub use _nats::{
    NATS_KEY, NATS_LOOPBACK_PREFIX, NatsClusterEndpoint, NatsDeclaration, NatsSettings,
    NatsTransport, nats_loopback_port, parse_nats_cluster_url,
};
pub use _regenerable::{EntryRefusal, REGENERABLE_KEY, RegenerablePath, withholds_reclamation};
pub use _render::render_yaml;
pub use _review::{REVIEW_AUTOMATIC_KEY, REVIEW_NEEDED_EVENT, REVIEW_PROCEDURE, REVIEW_ROLE};
pub use _root::{RootDocument, classify_root};
#[cfg(test)]
pub(crate) use _runtime::install_fixture as install_runtime_fixture;
pub use _runtime::{
    Env, LegacyHistoryNormalizer, NativeCapabilities, RuntimeDeclaration, WorkflowCapability,
    install_runtime_declarations, resolve_runtime, runtime_declaration, runtime_declarations,
};
pub use _schema::{
    COMPANY_SCHEMA_VERSION, GLOBAL_SCHEMA_VERSION, LayerKind, PROJECT_SCHEMA_VERSION,
    SHIPPED_BLUEPRINT_ENGINES, describe_schema, editor_schema, layer_json_schema,
};
pub use _skill_values::SkillValues;
pub use _thread_retention::withholds_thread_retention;
pub use _validate::{
    connector_nats_finding, connector_procedure_finding, connector_role_procedure_finding,
    validate, validate_local,
};
pub use _webhooks::{
    Ingress, SigningSecrets, WebhookProtocol, WebhookSource, WebhookSources, ingress_url_admitted,
    webhook_domain, webhook_name,
};

use crate::home::Home;
use crate::ids::ProjectSlug;

pub use _secrets::{
    SecretSource, SecretValue, generate_secret, generate_secret_in, resolve_secret,
    resolve_secret_from, set_secret, set_secret_in,
};

/// The project slug the repository rooted at `repo_root` declares in its
/// project layer; `None` when it has no project layer or declares none.
///
/// Docs, publication, repository and specs read the slug through this
/// signature.
pub fn project_slug(repo_root: &Path) -> Result<Option<ProjectSlug>, ConfigError> {
    let layer = Layer::Project(repo_root.to_path_buf());
    let home = Home::at_user_home(repo_root.into());
    let path = repo_root.join(CONFIG_FILE_NAME);
    let Some(value) = _layer::inspect_layer(&home, &layer)?.value else {
        return Ok(None);
    };
    match value.get("project") {
        None | Some(serde_yaml_ng::Value::Null) => Ok(None),
        Some(raw) => {
            let text = raw.as_str().unwrap_or_default();
            ProjectSlug::parse(text)
                .map(Some)
                .map_err(|source| ConfigError::Slug { path, source })
        }
    }
}

/// Whether `module` is switched on in the effective configuration: the
/// project layer of `repo_root` (when given) over the global layer of
/// `home`; off when neither sets it.
///
/// Commands of optional modules and the CLI's wiring read switches through
/// this signature.
pub fn module_enabled(
    home: &Home,
    repo_root: Option<&Path>,
    module: Module,
) -> Result<bool, ConfigError> {
    Configuration::load(home, repo_root)?.module_enabled(module)
}

/// One folder below `~/.instrukt/companies/`: its name and its document as
/// read, or why it is not a company.
pub type CompanyHome = (ProjectSlug, Result<Configuration, ConfigError>);

/// One recognized company on this computer: its key and home folder.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ListedCompany {
    pub company: ProjectSlug,
    pub home: PathBuf,
}

/// The recognized companies on this computer: every folder below
/// `~/.instrukt/companies/` holding a valid company settings document
/// (`project/instrukt/spec/feature/configuration/company-homes`), sorted by
/// key, with its home path.
///
/// Valid older committed `company.yaml` documents are read converted in memory
/// with nothing written. Folders that hold no valid company settings document
/// are omitted; newer or below-baseline unsupported schema versions and
/// unreadable companies directories are propagated.
pub fn list_companies(home: &Home) -> Result<Vec<ListedCompany>, ConfigError> {
    let mut companies = Vec::new();
    for (company, entry) in company_homes(home)? {
        match entry {
            Ok(_) => companies.push(ListedCompany {
                home: home.company_dir(&company),
                company,
            }),
            Err(
                ConfigError::NoLayer { .. }
                | ConfigError::NotACompany { .. }
                | ConfigError::Parse { .. }
                | ConfigError::NotAMapping { .. }
                | ConfigError::LinkedCompanyDocument { .. }
                | ConfigError::Read { .. },
            ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(companies)
}

/// The company homes on this computer: every folder below
/// `~/.instrukt/companies/` whose name is a valid company name, with its
/// document read as [`Configuration::load_company`] reads it. A folder
/// without a valid settings document is listed with the reason it is not a
/// company; nothing is served or run for it.
pub fn company_homes(home: &Home) -> Result<Vec<CompanyHome>, ConfigError> {
    Ok(company_folders(home)?
        .into_iter()
        .map(|(name, unreadable)| {
            let config = match unreadable {
                Some(error) => Err(error),
                None => Configuration::load_company(home, &name),
            };
            (name, config)
        })
        .collect())
}

/// The folders below `~/.instrukt/companies/` whose name is a valid company
/// name, sorted, each with why it cannot be inspected; nothing in them is
/// read.
pub fn company_folders(
    home: &Home,
) -> Result<Vec<(ProjectSlug, Option<ConfigError>)>, ConfigError> {
    let dir = home.companies_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(ConfigError::Read { path: dir, source }),
    };
    let mut folders = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| ConfigError::Read {
            path: dir.clone(),
            source,
        })?;
        let folder = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let unreadable = match std::fs::metadata(&path) {
            Ok(metadata) if !metadata.is_dir() => continue,
            Ok(_) => None,
            Err(source) => Some(ConfigError::Read { path, source }),
        };
        let Ok(name) = ProjectSlug::parse(&folder) else {
            tracing::warn!(event = "company_home_invalid", folder = %folder, "not a valid company name");
            continue;
        };
        folders.push((name, unreadable));
    }
    folders.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    Ok(folders)
}

/// Whether text is an exact protected machine-local secret reference.
pub fn is_secret_reference(text: &str) -> bool {
    _secrets::reference(text).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::Opening;

    fn test_home(dir: &tempfile::TempDir) -> Home {
        Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Quiet)
    }

    #[test]
    fn list_companies_returns_empty_when_companies_dir_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        let home = test_home(&dir);
        assert_eq!(list_companies(&home).unwrap(), Vec::new());
    }

    #[test]
    fn list_companies_returns_sorted_valid_companies_and_omits_non_company_folders() {
        let dir = tempfile::tempdir().unwrap();
        let home = test_home(&dir);
        let companies = home.companies_dir();
        std::fs::create_dir_all(&companies).unwrap();

        // Valid current company (`northwind`) and valid older committed v7 company (`acme`).
        let northwind_dir = companies.join("northwind");
        std::fs::create_dir_all(&northwind_dir).unwrap();
        std::fs::write(
            northwind_dir.join(COMPANY_DOCUMENT),
            format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: northwind\n"),
        )
        .unwrap();

        let acme_dir = companies.join("acme");
        std::fs::create_dir_all(&acme_dir).unwrap();
        let older_bytes = format!(
            "schema_version: {}\ncompany: acme\n",
            LayerKind::Company.baseline_schema_version()
        );
        let acme_doc = acme_dir.join(COMPANY_DOCUMENT);
        std::fs::write(&acme_doc, &older_bytes).unwrap();

        // Non-company entries: missing document, misnamed identity, invalid YAML,
        // non-mapping YAML, symlinked company.yaml, non-slug directory, plain file.
        std::fs::create_dir_all(companies.join("empty")).unwrap();

        let misnamed = companies.join("misnamed");
        std::fs::create_dir_all(&misnamed).unwrap();
        std::fs::write(
            misnamed.join(COMPANY_DOCUMENT),
            format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n"),
        )
        .unwrap();

        let broken_yaml = companies.join("broken-yaml");
        std::fs::create_dir_all(&broken_yaml).unwrap();
        std::fs::write(broken_yaml.join(COMPANY_DOCUMENT), "schema_version: [\n").unwrap();

        let non_mapping = companies.join("non-mapping");
        std::fs::create_dir_all(&non_mapping).unwrap();
        std::fs::write(non_mapping.join(COMPANY_DOCUMENT), "- not-a-mapping\n").unwrap();

        #[cfg(unix)]
        {
            let linked = companies.join("linked");
            std::fs::create_dir_all(&linked).unwrap();
            let target = dir.path().join("outside-company.yaml");
            std::fs::write(
                &target,
                format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: linked\n"),
            )
            .unwrap();
            std::os::unix::fs::symlink(&target, linked.join(COMPANY_DOCUMENT)).unwrap();
        }

        std::fs::create_dir_all(companies.join("Not_A_Slug")).unwrap();
        std::fs::write(companies.join("README.txt"), "notes\n").unwrap();

        let listed = list_companies(&home).unwrap();
        assert_eq!(
            listed,
            vec![
                ListedCompany {
                    company: ProjectSlug::parse("acme").unwrap(),
                    home: acme_dir,
                },
                ListedCompany {
                    company: ProjectSlug::parse("northwind").unwrap(),
                    home: northwind_dir,
                },
            ]
        );
        // Converting an older committed company.yaml in memory leaves the file unchanged.
        assert_eq!(std::fs::read_to_string(&acme_doc).unwrap(), older_bytes);
    }

    #[test]
    fn list_companies_propagates_newer_and_unsupported_schema_errors() {
        let dir = tempfile::tempdir().unwrap();
        let home = test_home(&dir);
        let future = home.companies_dir().join("future");
        std::fs::create_dir_all(&future).unwrap();
        std::fs::write(
            future.join(COMPANY_DOCUMENT),
            format!(
                "schema_version: {}\ncompany: future\n",
                COMPANY_SCHEMA_VERSION + 1
            ),
        )
        .unwrap();
        assert!(matches!(
            list_companies(&home),
            Err(ConfigError::NewerSchema { found, current, .. })
                if found == COMPANY_SCHEMA_VERSION + 1 && current == COMPANY_SCHEMA_VERSION
        ));

        let legacy_dir = tempfile::tempdir().unwrap();
        let legacy_home = test_home(&legacy_dir);
        let baseline = LayerKind::Company.baseline_schema_version();
        let legacy = legacy_home.companies_dir().join("legacy");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(
            legacy.join(COMPANY_DOCUMENT),
            format!("schema_version: {}\ncompany: legacy\n", baseline - 1),
        )
        .unwrap();
        assert!(matches!(
            list_companies(&legacy_home),
            Err(ConfigError::UnsupportedSchema { found, baseline: b, .. })
                if found == baseline - 1 && b == baseline
        ));
    }
}
