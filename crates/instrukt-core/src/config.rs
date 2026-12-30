//! The configuration context: `instrukt.yaml` in a global and a project
//! layer (`docs/project/spec/domain/configuration.md`).
//!
//! One capability: answer, validate, migrate and safely change layered
//! configuration. Readers take a [`Configuration`] (the effective
//! configuration, or the global layer alone) and read keys by dotted path
//! with interpolation, or through typed accessors. Writers address one
//! [`Layer`]: [`init`], [`migrate`], [`patch`] against a [`revision`], and
//! [`validate`].

mod _active_todos;
mod _admitted;
mod _agents;
mod _agents_file;
mod _autostart;
mod _backup;
mod _capabilities;
mod _channel;
mod _committed;
mod _company;
mod _company_document;
mod _connectors;
mod _conversation_routes;
mod _disk_headroom;
mod _edit;
mod _effective;
mod _email;
mod _email_responder;
mod _error;
mod _features;
mod _feedback;
mod _generation;
mod _github_org;
mod _helpdesk;
mod _home_owner;
mod _identity;
mod _inboxes;
mod _interpolate;
mod _jailed;
mod _layer;
mod _llm;
mod _machine;
mod _mcp;
mod _merge;
mod _migrate;
mod _module;
mod _nats;
mod _notify;
mod _regenerable;
mod _render;
mod _review;
mod _root;
mod _runtime;
mod _schema;
mod _secrets;
mod _skill_values;
mod _sweep;
mod _thread_retention;
mod _tunnel;
mod _url;
mod _validate;
mod _vendor;
mod _webhooks;

use std::path::{Path, PathBuf};

pub use _agents::{
    AgentSelection, Agents, COMPANY_AGENT_ROLE, Effort, FEEDBACK_CURATOR_ROLE, HarnessKind,
    Profile, RoleCandidate, RoleSelection, SHIPPED_AGENTS, TODO_OWNER_ROLE,
};
pub use _agents_file::{agents_revision, agents_value, patch_agents};
pub use _vendor::ModelVendor;

pub use _active_todos::RUNNER_MAX_ACTIVE_TODOS_KEY;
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
    CompanyCapabilities, CompanyCapabilitiesFinding, ProjectedCompanyProcedure, ProjectedConnector,
    ProjectedService, committed_company_capabilities,
};
pub use _channel::{CHANNEL_KEY, ReleaseChannel};
pub use _committed::committed_tree_blob;
pub use _company::{DeclaredCompanyProcedure, Member, Members};
pub use _company_document::{COMPANY_DOCUMENT, write_company_settings};
pub use _connectors::{
    ConnectorAdmit, DeclaredConnector, SessionScope, connector_declaration,
    install_connector_declarations, withholds_visitor_admission,
};
pub use _conversation_routes::{
    AdmittedConversationRoute, AdmittedRouteDelivery, AdmittedRoutePairing,
    CONVERSATION_ROUTES_KEY, ConversationRoute, ConversationRouteDelivery,
    ConversationRouteIdentity, ResolvedRouteKey, RoutePairing, https_ingress_url_admitted,
    is_valid_route_token, is_valid_xkey_public, withholds_conversation_route,
};
pub use _disk_headroom::{
    BYTES_PER_GIB, DEFAULT_DISK_HEADROOM_FLOOR_GIB, DISK_HEADROOM_RECOVERY_MARGIN_GIB,
    DiskHeadroomRefusal, DiskHeadroomThresholds, MAX_DISK_HEADROOM_FLOOR_GIB,
    MIN_DISK_HEADROOM_FLOOR_GIB, RUNNER_DISK_HEADROOM_FLOOR_KEY,
};
pub use _effective::{BoardRef, Configuration, OfflineDefaults, WatchPurpose, WatchedRef};
pub use _email::{
    DEFAULT_EMAIL_TLS, EMAIL_KEY, EmailAdmission, EmailConfig, EmailTlsMode, has_control_chars,
    parse_mailbox, withholds_email,
};
pub use _email_responder::{
    DEFAULT_EMAIL_ANSWERING_PROCEDURE, DEFAULT_EMAIL_REVIEWING_PROCEDURE, EMAIL_RESPONDERS_KEY,
    EmailDraftToolConfig, EmailListToolConfig, EmailResponderAlertConfig, EmailResponderConfig,
    EmailResponderMode, EmailResponderToolsConfig, EmailSendToolConfig, withholds_email_responders,
};
pub use _error::{ConfigError, Finding, FindingDoor, FindingKind, Findings};
pub use _features::{Feature, Unavailable, availability as feature_availability};
pub use _feedback::{
    FEEDBACK_KEY, FEEDBACK_OFF, FEEDBACK_UPSTREAM, FeedbackAdmission, FeedbackCurationConfig,
    FeedbackReceiverConfig, FeedbackSenderConfig, UPSTREAM_FEEDBACK_URL,
    inspect_global_feedback_curation, inspect_global_feedback_receiver,
    inspect_global_feedback_sender, withholds_feedback,
};
pub use _generation::{
    CreationFlag, Generation, GenerationFacts, GenerationRefusal, GenerationRequest, admit_home,
    company_overview_source, company_repository, decide as decide_generation, skeleton_layer,
    write_skeleton,
};
pub use _github_org::{GITHUB_ORG_KEY, admit_github_org};
pub use _helpdesk::{
    DEFAULT_HELPDESK_CONVERSATIONS_RETENTION_SECS, DEFAULT_HELPDESK_DAILY_MESSAGE_CAP,
    DEFAULT_HELPDESK_QUIET_WINDOW_SECS, DEFAULT_HELPDESK_TOOL_STEPS_RETENTION_SECS,
    DEFAULT_HELPDESK_VERIFICATION_TTL_SECS, DEFAULT_HELPDESK_VERIFIED_LINKS_RETENTION_SECS,
    DEFAULT_PUBLIC_HELPDESK_PROCEDURE, HELPDESK_KEY, HelpdeskConfig, HelpdeskCustomerLookupConfig,
    HelpdeskHandoverConfig, HelpdeskRetentionConfig, INTERNAL_HANDOVER_CONNECTOR_KINDS,
    withholds_helpdesk,
};
pub use _home_owner::{HomeOwner, home_owner};
pub use _identity::{
    COMPANY_NAME_KEY, CatalogOwner, CatalogOwnerFinding, CompanyIdentity, CompanyName,
    CompanyNameError, IdentityFinding, catalog_owner, company_identity,
    company_key_from_repository,
};
pub use _inboxes::{
    COMPANY_MAIL_RECEIVED_EVENT, CompanyInboxConfig, DEFAULT_INBOX_LABEL_IDS, INBOXES_KEY,
    InboxClientRef, InboxProvider, withholds_inboxes,
};
pub use _jailed::{
    DEFAULT_JAILED_IMAGE, DEFAULT_REJECTED_CUSTOMER_FLAGS, JAILED_RUNTIME_KEY, JailedCliTool,
    JailedProviderCandidate, JailedRuntimeConfig, SUPPORTED_JAILED_PROVIDERS,
    withholds_jailed_runtime,
};
pub use _layer::{
    CONFIG_FILE_NAME, InitOutcome, Layer, LayerInspection, MigrationOutcome, Revision,
    bring_current, committed_root_document, converted_company_document, converted_project_layer,
    document_lock_path, init, inspect_layer, migrate, parse_patch, patch, review_switch,
    review_target, revision, unloadable_machine_layer,
};
pub use _llm::{
    DEFAULT_LLM_TIMEOUT_SECS, DEFAULT_TRANSCRIPTION_TIMEOUT_SECS, LLM_KEY, LLM_SCREENING_KEY,
    LLM_TRANSCRIPTION_KEY, LlmAdmission, LlmEndpointConfig, LlmEndpoints, MAX_LLM_TIMEOUT_SECS,
    MIN_LLM_TIMEOUT_SECS, inspect_global_screening, inspect_global_transcription,
    unmet_todos_screening, validate_todos_screening, withholds_llm, withholds_llm_screening,
    withholds_llm_transcription, withholds_todos,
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
pub use _notify::{ConnectorNotify, Notify};
pub use _regenerable::{EntryRefusal, REGENERABLE_KEY, RegenerablePath, withholds_reclamation};
pub use _render::render_yaml;
pub use _review::{
    REVIEW_AUTOMATIC_KEY, REVIEW_NEEDED_EVENT, REVIEW_OWNER_APPROVAL_KEY, REVIEW_PROCEDURE,
    REVIEW_ROLE,
};
pub use _root::{RootDocument, classify_root};
#[cfg(test)]
pub(crate) use _runtime::install_fixture as install_runtime_fixture;
pub use _runtime::{
    Env, LegacyHistoryNormalizer, MediaTypeByteLimit, NativeCapabilities, RuntimeDeclaration,
    TurnFileLimitTracker, TurnFileLimitViolation, TurnFileLimits, WorkflowCapability,
    install_runtime_declarations, resolve_runtime, runtime_declaration, runtime_declarations,
};
pub use _schema::{
    COMPANY_SCHEMA_VERSION, GLOBAL_SCHEMA_VERSION, LayerKind, PROJECT_SCHEMA_VERSION,
    SHIPPED_BLUEPRINT_ENGINES, describe_schema, editor_schema, layer_json_schema,
};
pub use _skill_values::SkillValues;
pub use _sweep::{DEFAULT_SWEEP, MIN_SWEEP, RUNNER_SWEEP_KEY, SweepRefusal, default_sweep_text};
pub use _thread_retention::withholds_thread_retention;
pub use _tunnel::{
    DEFAULT_TUNNEL_METRICS_PORT, INGRESS_TUNNEL_KEY, TunnelAdmission, TunnelConfig,
    inspect_global_tunnel, withholds_tunnel,
};
pub use _validate::{
    connector_nats_finding, connector_procedure_finding, connector_role_procedure_finding,
    validate, validate_local,
};
pub use _webhooks::{
    Ingress, SigningSecrets, WebhookProtocol, WebhookSource, WebhookSources, ingress_url_admitted,
    webhook_domain, webhook_name,
};
pub use instrukt_connector::{
    CONVERSATION_INGRESS_DEADLINE, CONVERSATION_INGRESS_MAX_BODY_BYTES,
    CONVERSATION_INGRESS_MAX_HEADER_VALUE_BYTES, CONVERSATION_INGRESS_MAX_HEADERS,
};

use crate::home::Home;
use crate::ids::ProjectSlug;

pub use _secrets::{
    SecretSource, SecretValue, ensure_generated_secret, ensure_generated_secret_in,
    generate_secret, generate_secret_in, resolve_secret, resolve_secret_from, set_secret,
    set_secret_in,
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
