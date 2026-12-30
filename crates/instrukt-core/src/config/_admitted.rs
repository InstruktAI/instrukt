//! The admitted configuration generation: what a long-lived runner uses in
//! place of reading files. The machine layer, the agent profiles, each
//! company home with its connector secrets resolved, and each published
//! project's layer are loaded and validated together. A runner builds one
//! when it starts and again on every wake; a complete valid one replaces the
//! current generation for every consumer at once, and an invalid one leaves
//! the current generation in force while its findings are reported. A hand
//! edit made while the runner runs is therefore used whole or not at all.
//!
//! Each document is read once per generation: what is validated is what is
//! admitted. A runner serves its current generation ([`serve`]): in its
//! process the configuration and profile loaders answer the admitted values
//! instead of the files, so no part of it reads them on its own.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use serde_yaml_ng::Value;

use super::_company::DeclaredCompanyProcedure;
use super::_connectors::DeclaredConnector;
use super::_conversation_routes::AdmittedConversationRoute;
use super::_email::{EmailAdmission, withholds_email};
use super::_error::{ConfigError, Finding, FindingKind};
use super::_layer::{
    Layer, inspected, read_committed_root_document, read_committed_root_document_with_head,
    read_usable,
};
use super::_llm::LlmAdmission;
use super::_module::Module;
use super::_secrets::SecretSnapshot;
use super::_validate::{Given, findings_given};
use super::{Agents, Configuration, SecretSource};
use crate::home::Home;
use crate::ids::ProjectSlug;
use crate::publication::PublishedRecord;

/// Why no generation could be built: the machine layer or the agent
/// profiles are invalid, or the published projects cannot be listed.
#[derive(Debug, thiserror::Error)]
pub enum AdmissionError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Publication(#[from] crate::publication::PublicationStateError),
}

/// One admitted generation.
#[derive(Debug, Clone)]
pub struct Admitted {
    global: Configuration,
    /// The machine layer as admitted, from which project layers combine.
    global_layer: Option<Value>,
    agents: Arc<Agents>,
    companies: Vec<AdmittedCompany>,
    projects: Vec<AdmittedProject>,
    /// Admitted global inbound conversation routes (`ingress.conversations`),
    /// keyed by opaque route token, excluding any route withheld due to local
    /// conflict or missing local secret.
    conversation_routes: BTreeMap<String, AdmittedConversationRoute>,
    /// The retention window admitted: `None` while it is off or withheld.
    thread_retention: Option<jiff::SignedDuration>,
    /// Whether global `backup` findings withheld home backup admission.
    backup_withheld: bool,
    /// Whether global `ingress.tunnel` findings withheld outbound tunnel admission.
    tunnel_withheld: bool,
    /// Whether global `llm` / `llm.screening` findings withheld screening admission.
    llm_screening_withheld: bool,
    /// Whether global `llm` / `llm.transcription` findings withheld transcription admission.
    llm_transcription_withheld: bool,
    /// Global `llm.transcription` admission resolved once for this generation.
    llm_transcription: LlmAdmission,
    /// Whether global `feedback` findings withheld feedback admission without
    /// refusing independent routes or other capabilities.
    feedback_withheld: bool,
    /// Whether `TodosNeedScreening` withheld todos admission.
    todos_withheld: bool,
    /// Whether event responses are active on this machine (`runner.runtime`
    /// configured or receive-only ingress).
    events_active: bool,
    /// Whether event delivery is withheld (missing `nats` transport or
    /// runtime lacking standing-agents capability).
    events_withheld: bool,
}

/// A company home admitted with its generation.
#[derive(Debug, Clone)]
pub struct AdmittedCompany {
    pub name: ProjectSlug,
    pub config: Configuration,
    /// The configuration of a caller in the company's home directory: the
    /// machine layer with the home's own project layer, if it has one, as
    /// admitted. The company's settings are never part of it: they are
    /// read as [`AdmittedCompany::config`].
    pub home_config: Configuration,
    /// The company's home directory.
    pub dir: PathBuf,
    /// The exact canonical default-branch commit SHA admitted for this company
    /// home (matching the `company.yaml` read), used to pin committed template
    /// overrides to the same revision.
    pub committed_head: Option<String>,
    /// The connectors it declared, as its document declares them.
    pub connectors: Vec<DeclaredConnector>,
    /// Optional committed IANA timezone identifier for scheduled procedures.
    pub timezone: Option<String>,
    /// Committed company procedures declared in `company.yaml`,
    /// sorted by entry key.
    pub procedures: Vec<DeclaredCompanyProcedure>,
    /// Outbound transactional SMTP admission for this company home, kept
    /// separate from [`AdmittedCompany::secrets`] so SMTP key rotation or
    /// withholding never restarts or affects messaging connectors.
    pub email: EmailAdmission,
    /// Optional per-company jailed runtime configuration (`jailed_runtime`),
    /// `None` when unconfigured or withheld.
    pub jailed_runtime: Option<super::JailedRuntimeConfig>,
    /// Findings withholding `jailed_runtime` admission without breaking
    /// unrelated company capabilities.
    pub jailed_runtime_findings: Vec<Finding>,
    /// Per-company help-desk configuration (`helpdesk`, defaults when omitted
    /// or withheld).
    pub helpdesk: super::HelpdeskConfig,
    /// Findings withholding `helpdesk` configuration without breaking
    /// unrelated company capabilities.
    pub helpdesk_findings: Vec<Finding>,
    /// Admitted shared-mailbox inbound email responders (`email_responders`,
    /// excluding any entries withheld by `email_responder_findings`).
    pub email_responders: Vec<super::EmailResponderConfig>,
    /// Findings withholding `email_responders` entries without breaking
    /// unrelated company capabilities.
    pub email_responder_findings: Vec<Finding>,
    /// Admitted push-triggered shared company inboxes (`inboxes`, excluding
    /// any entries withheld by `inbox_findings`).
    pub inboxes: Vec<super::CompanyInboxConfig>,
    /// Findings withholding `inboxes` entries without breaking unrelated
    /// company capabilities.
    pub inbox_findings: Vec<Finding>,
    /// Per-connector prerequisite findings withholding `public_visitors`
    /// execution on each named public connector (empty when ready).
    pub visitor_findings: BTreeMap<String, Vec<Finding>>,
    /// Each `${NAME}` reference its connectors make, resolved from its own
    /// secrets file by the read admission validated.
    pub secrets: AdmittedSecrets,
}

/// The secrets a company's declared connectors reference, by `${NAME}`
/// reference: present and nonblank when its generation was admitted.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AdmittedSecrets(std::collections::BTreeMap<String, String>);

impl AdmittedSecrets {
    /// The value admitted for `reference`, if the company's connectors make
    /// that reference.
    pub fn resolve(&self, reference: &str) -> Option<&str> {
        self.0.get(reference).map(String::as_str)
    }
}

impl std::fmt::Debug for AdmittedSecrets {
    /// The references, never their values.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

/// A published project the generation considers, with what is admitted for
/// it on this computer.
#[derive(Debug, Clone)]
pub struct AdmittedProject {
    pub slug: ProjectSlug,
    pub checkout: PathBuf,
    pub config: Configuration,
    /// Todos or event responses active, admitted or not: the runner considers
    /// the project (its `main` is kept current) whatever a finding withholds,
    /// since a finding withholds only its own capability's work.
    pub switched: bool,
    /// Todos switched on and admitted: no finding against `modules.todos`.
    pub todos: bool,
    /// Event responses active and admitted: never true while event delivery is
    /// withheld on this machine (missing transport or runtime capability) or
    /// the project's layer has `NoCompanyIdentity`.
    pub events: bool,
    /// History switched on globally and admitted for this project: the project
    /// layer validates without unrelated findings.
    pub history: bool,
    /// Automatic review switched on with event responses admitted and no
    /// finding at `review.automatic` that needs no GitHub. Whether the two
    /// identities are ready is asked where review is done.
    pub review: bool,
    /// Contributor pull-request intake switched on with automatic review and
    /// todos admitted and no finding at `review.contributor_intake`.
    pub contributor_intake: bool,
    /// Worktree reclamation of the declared regenerable output admitted: no
    /// finding stands at `regenerable`.
    pub reclamation: bool,
}

/// A generation as built from the files, with what was not admitted.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub generation: Admitted,
    /// Why a company, a project or a project's events were not admitted.
    pub findings: Vec<Finding>,
    /// Every company home and every published project's layer was admitted.
    /// Only a complete candidate replaces a running generation; a finding
    /// that withholds a module of a project never blocks one.
    pub complete: bool,
}

impl Admitted {
    /// Builds a generation from the files, reading each once. An invalid
    /// machine layer or `agents.yaml` refuses it: nothing can run on them;
    /// a machine layer whose only findings withhold thread retention or home
    /// backup is admitted with those capabilities withheld and its findings
    /// reported. A company home that does not validate, or a project whose
    /// layer cannot be read, is left out with its findings and makes the
    /// candidate incomplete; a finding against a project's module withholds
    /// that module.
    pub fn load(home: &Home) -> Result<Candidate, AdmissionError> {
        // Admission reads and never writes: the global document obeys `home`'s
        // opening policy (in-memory conversion on diagnostic/boundary openings,
        // `OlderSchema` refusal otherwise), and profiles default to shipped ones
        // when absent.
        let global_path = home.global_config();
        let global_layer = read_usable(home, &Layer::Global)?;
        let agents_path = home.agents_file();
        let agents_bytes = match std::fs::read(&agents_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(source) => {
                return Err(ConfigError::Read {
                    path: agents_path,
                    source,
                }
                .into());
            }
        };
        let agents = Arc::new(Agents::from_documents(agents_bytes)?);
        let records: Vec<PublishedRecord> = PublishedRecord::load_all(home)?;
        let mut layers = Vec::new();
        for record in &records {
            if !record.checkout.is_dir() {
                tracing::warn!(event = "project_checkout_missing", project = %record.project, checkout = %record.checkout.display());
                continue;
            }
            let layer = Layer::Project(record.checkout.clone());
            let document = record.checkout.join(super::CONFIG_FILE_NAME);
            let value = read_committed_root_document(&record.checkout, super::CONFIG_FILE_NAME)
                .and_then(|doc| {
                    doc.map(|doc| {
                        super::_layer::inspected_over(
                            &layer,
                            &document,
                            doc.value,
                            global_layer.as_ref(),
                        )
                    })
                    .transpose()
                })
                .map_err(|error| unreadable(document.clone(), &error));
            layers.push((record, value));
        }
        let read_layers: Vec<(PathBuf, Option<Value>)> = layers
            .iter()
            .filter_map(|(record, value)| {
                value
                    .as_ref()
                    .ok()
                    .map(|value| (record.checkout.clone(), value.clone()))
            })
            .collect();
        let given = Given {
            global: Some(global_layer.as_ref()),
            agents: Some(&agents),
            projects: Some(&read_layers),
            secrets: None,
            admit_routes_separately: true,
            skip_procedure_publication_check: true,
        };
        let mut findings = Vec::new();
        let mut thread_retention = super::_thread_retention::admitted(global_layer.as_ref());
        let mut backup_withheld = false;
        let mut tunnel_withheld = false;
        let mut llm_screening_withheld = false;
        let mut llm_transcription_withheld = false;
        let mut feedback_withheld = false;
        let mut todos_withheld = false;
        let mut machine_events_withheld = false;
        if let Some(value) = &global_layer {
            let found = findings_given(home, &Layer::Global, &global_path, value, given)?;
            match admit_machine_layer(found) {
                MachineLayer::Admitted => {}
                MachineLayer::Withheld {
                    findings: found,
                    thread_retention: withhold_retention,
                    backup: withhold_backup,
                    tunnel: withhold_tunnel,
                    llm_screening: withhold_llm_screening,
                    llm_transcription: withhold_llm_transcription,
                    feedback: withhold_feedback,
                    todos: withhold_todos,
                    events: withhold_events,
                } => {
                    if withhold_retention {
                        thread_retention = None;
                    }
                    backup_withheld = withhold_backup;
                    tunnel_withheld = withhold_tunnel;
                    llm_screening_withheld = withhold_llm_screening;
                    llm_transcription_withheld = withhold_llm_transcription;
                    feedback_withheld = withhold_feedback;
                    todos_withheld = withhold_todos;
                    machine_events_withheld = withhold_events;
                    findings.extend(found);
                }
                MachineLayer::Refused(found) => {
                    return Err(ConfigError::Invalid(super::Findings(found)).into());
                }
            }
        }
        let llm_transcription = if llm_transcription_withheld {
            let withheld = findings
                .iter()
                .filter(|f| super::withholds_llm_transcription(f))
                .cloned()
                .collect();
            LlmAdmission::Withheld(withheld)
        } else if let Some(value) = &global_layer {
            let admission = super::_llm::admit_purpose_from_layer(
                home,
                &global_path,
                value,
                super::LLM_TRANSCRIPTION_KEY,
                super::DEFAULT_TRANSCRIPTION_TIMEOUT_SECS,
            )?;
            if matches!(admission, LlmAdmission::Withheld(_)) {
                llm_transcription_withheld = true;
            }
            admission
        } else {
            LlmAdmission::Unconfigured
        };
        let global = Configuration::from_layers(home, global_layer.clone(), None)?.pinned(&agents);
        let events_active = global.events_active(home)?;
        let missing_transport = events_active && global.nats_declaration()?.is_none();
        if missing_transport {
            findings.push(Finding {
                document: global_path.clone(),
                key: super::NATS_KEY.into(),
                kind: FindingKind::EventsNeedTransport,
                message: "event transport is not configured yet; run `instrukt install`".into(),
                door: super::_error::FindingDoor::ConfigValidate,
            });
        }
        let events_withheld = machine_events_withheld || missing_transport;
        let mut complete = true;
        let mut companies = Vec::new();
        for (name, unreadable_folder) in super::company_folders(home)? {
            let admitted = match unreadable_folder {
                Some(error) => Err(vec![unreadable(home.company_dir(&name), &error)]),
                None => admit_company(home, &name, &agents, given),
            };
            match admitted {
                Ok(Some((mut company, company_findings))) => {
                    findings.extend(company_findings);
                    if !company.connectors.is_empty()
                        && let Some(finding) = super::_validate::connector_nats_finding(
                            home,
                            &name,
                            global_layer.as_ref(),
                        )
                    {
                        company.connectors.clear();
                        findings.push(finding);
                    } else {
                        let mut retained = Vec::with_capacity(company.connectors.len());
                        for connector in company.connectors {
                            if connector.admit != super::ConnectorAdmit::PublicVisitors
                                && let Some(finding) =
                                    super::_validate::connector_role_procedure_finding(
                                        home,
                                        &name,
                                        &connector.key,
                                        connector.role.as_str(),
                                        Some(&agents),
                                    )
                            {
                                findings.push(finding);
                            } else {
                                retained.push(connector);
                            }
                        }
                        company.connectors = retained;
                    }
                    companies.push(company);
                }
                Ok(None) => {}
                Err(found) => {
                    complete = false;
                    findings.extend(found);
                }
            }
        }
        // Reject cross-company loopback port collisions among admitted
        // connectors declaring `Rule::Port` fields.
        let mut claimed_ports: BTreeMap<u16, (ProjectSlug, String)> = BTreeMap::new();
        for company in &mut companies {
            let doc_path = company.dir.join(super::COMPANY_DOCUMENT);
            let mut retained = Vec::with_capacity(company.connectors.len());
            for connector in std::mem::take(&mut company.connectors) {
                let mut collision = None;
                if let Some(kind) = super::_connectors::declaration(&connector.kind) {
                    for field in kind.fields {
                        if !matches!(field.rule, instrukt_connector::Rule::Port { .. }) {
                            continue;
                        }
                        if let Some(port) = connector
                            .entry
                            .get(field.name)
                            .and_then(Value::as_u64)
                            .and_then(|n| u16::try_from(n).ok())
                            .filter(|p| *p >= 1024)
                        {
                            if let Some((owner_company, owner_connector)) = claimed_ports.get(&port)
                            {
                                collision = Some((
                                    field.name,
                                    port,
                                    owner_company.clone(),
                                    owner_connector.clone(),
                                ));
                                break;
                            }
                            claimed_ports
                                .insert(port, (company.name.clone(), connector.key.clone()));
                        }
                    }
                }
                if let Some((field_name, port, owner_company, owner_connector)) = collision {
                    findings.push(Finding {
                        document: doc_path.clone(),
                        key: format!("connectors.{}.{field_name}", connector.key),
                        kind: FindingKind::InvalidValue,
                        message: format!(
                            "port {port} collides with company `{owner_company}` connector `{owner_connector}`"
                        ),
                        door: super::_error::FindingDoor::ConfigValidate,
                    });
                } else {
                    retained.push(connector);
                }
            }
            company.connectors = retained;
        }
        let conversation_routes = if let Some(value) = &global_layer {
            let this = crate::machine::existing_machine_id(home).ok().flatten();
            let (admitted_routes, route_findings) =
                super::_conversation_routes::admit_local_bindings(
                    home,
                    value,
                    this.as_ref(),
                    Some(&companies),
                    None,
                );
            findings.extend(
                route_findings
                    .into_iter()
                    .map(|finding| finding.into_finding(global_path.clone())),
            );
            admitted_routes
        } else {
            BTreeMap::new()
        };
        let mut projects = Vec::new();
        let gates = ProjectGates {
            todos_withheld: todos_withheld || llm_screening_withheld,
            events_active,
            events_withheld,
        };
        for (record, value) in layers {
            match value.and_then(|value| admit_project(home, record, value, &agents, given, gates))
            {
                Ok((project, found)) => {
                    findings.extend(found);
                    projects.push(project);
                }
                Err(finding) => {
                    complete = false;
                    findings.push(finding);
                }
            }
        }
        Ok(Candidate {
            generation: Self {
                global,
                global_layer,
                agents,
                companies,
                projects,
                conversation_routes,
                thread_retention,
                backup_withheld,
                tunnel_withheld,
                llm_screening_withheld,
                llm_transcription_withheld,
                llm_transcription,
                feedback_withheld,
                todos_withheld,
                events_active,
                events_withheld,
            },
            findings,
            complete,
        })
    }

    /// Whether event responses are active and admitted on this machine.
    pub fn events_admitted(&self) -> bool {
        self.events_active && !self.events_withheld
    }

    /// Whether event responses are active on this machine but withheld.
    pub fn events_withheld(&self) -> bool {
        self.events_withheld
    }

    /// Whether global `backup` findings withheld home backup admission in this
    /// generation while leaving the rest of the global layer admitted.
    pub fn backup_withheld(&self) -> bool {
        self.backup_withheld
    }

    /// Whether global `ingress.tunnel` findings withheld outbound tunnel
    /// admission in this generation while leaving the rest of the global layer
    /// admitted.
    pub fn tunnel_withheld(&self) -> bool {
        self.tunnel_withheld
    }

    /// Whether global `llm` / `llm.screening` findings withheld screening
    /// admission in this generation while leaving the rest of the global layer
    /// admitted.
    pub fn llm_screening_withheld(&self) -> bool {
        self.llm_screening_withheld
    }

    /// Whether global `llm` / `llm.transcription` findings withheld
    /// transcription admission in this generation while leaving the rest of
    /// the global layer admitted.
    pub fn llm_transcription_withheld(&self) -> bool {
        self.llm_transcription_withheld
    }

    /// The machine's global `llm.transcription` admission resolved once for
    /// this generation.
    pub fn llm_transcription(&self) -> &LlmAdmission {
        &self.llm_transcription
    }

    /// Whether global `feedback` findings withheld feedback admission in this
    /// generation while leaving independent routes and capabilities admitted.
    pub fn feedback_withheld(&self) -> bool {
        self.feedback_withheld
    }

    /// Whether `TodosNeedScreening` withheld todos admission in this generation
    /// while leaving unrelated modules admitted.
    pub fn todos_withheld(&self) -> bool {
        self.todos_withheld
    }

    /// The computer's retention window as admitted: `None` while it is off,
    /// or withheld because the selected runtime cannot archive threads. The
    /// one read of the window for consumers.
    pub fn thread_retention(&self) -> Option<jiff::SignedDuration> {
        self.thread_retention
    }

    /// The machine layer as admitted, before any project layer combines
    /// with it.
    pub(super) fn global_layer(&self) -> Option<&Value> {
        self.global_layer.as_ref()
    }

    /// The admitted configuration for a caller in the directory `repo_root`:
    /// the machine layer for `None`, a published project's for its checkout,
    /// an admitted company's for its home directory, none for any other.
    pub(super) fn layer(&self, repo_root: Option<&std::path::Path>) -> Option<&Configuration> {
        let Some(root) = repo_root else {
            return Some(&self.global);
        };
        let same = |covered: &std::path::Path| {
            covered == root
                || matches!(
                    (covered.canonicalize(), root.canonicalize()),
                    (Ok(a), Ok(b)) if a == b
                )
        };
        self.projects
            .iter()
            .find(|project| same(&project.checkout))
            .map(|project| &project.config)
            .or_else(|| {
                self.companies
                    .iter()
                    .find(|company| same(&company.dir))
                    .map(|company| &company.home_config)
            })
    }

    /// The machine layer.
    pub fn global(&self) -> &Configuration {
        &self.global
    }

    /// The agent profiles.
    pub fn agents(&self) -> &Agents {
        &self.agents
    }

    /// The agent profiles, shared with what is prepared in this generation.
    pub fn shared_agents(&self) -> Arc<Agents> {
        Arc::clone(&self.agents)
    }

    /// The admitted company homes.
    pub fn companies(&self) -> &[AdmittedCompany] {
        &self.companies
    }

    /// The admitted company home `name`, if it is one.
    pub fn company(&self, name: &ProjectSlug) -> Option<&AdmittedCompany> {
        self.companies.iter().find(|company| &company.name == name)
    }

    /// The published projects whose configuration was admitted.
    pub fn projects(&self) -> &[AdmittedProject] {
        &self.projects
    }

    /// The admitted global inbound conversation routes, keyed by opaque route
    /// token.
    pub fn conversation_routes(&self) -> &BTreeMap<String, AdmittedConversationRoute> {
        &self.conversation_routes
    }

    /// One admitted inbound conversation route by its opaque route token.
    pub fn conversation_route(&self, route: &str) -> Option<&AdmittedConversationRoute> {
        self.conversation_routes.get(route)
    }

    /// The admitted inbound conversation route targeting `(company, connector)`,
    /// if any.
    pub fn conversation_route_for(
        &self,
        company: &ProjectSlug,
        connector: &str,
    ) -> Option<&AdmittedConversationRoute> {
        self.conversation_routes
            .values()
            .find(|route| &route.company == company && route.connector.as_str() == connector)
    }

    /// Admitted conversation routes whose destination computer is `computer`.
    pub fn conversation_routes_for_destination(
        &self,
        computer: &crate::machine::MachineId,
    ) -> Vec<&AdmittedConversationRoute> {
        self.conversation_routes
            .values()
            .filter(|route| route.computer() == computer)
            .collect()
    }

    /// Whether history extraction is on (machine-wide global setting).
    pub fn history_enabled(&self) -> Result<bool, ConfigError> {
        self.global.module_enabled(Module::History)
    }

    /// Whether `module` is on for the machine (global-only `History`) or any
    /// considered project (project-only `Todos`).
    pub fn module_anywhere(&self, module: Module) -> Result<bool, ConfigError> {
        match module {
            Module::Todos => Ok(self
                .projects
                .iter()
                .any(|project| project.todos && !self.todos_withheld)),
            Module::History => self.history_enabled(),
        }
    }
}

/// What the machine layer's findings admit.
#[derive(Debug, PartialEq)]
enum MachineLayer {
    /// No finding: the layer is admitted whole.
    Admitted,
    /// Only findings that withhold thread retention, home backup, LLM
    /// purposes, todos, and/or events: the layer is admitted with those
    /// capabilities withheld, and these are reported.
    Withheld {
        findings: Vec<Finding>,
        thread_retention: bool,
        backup: bool,
        tunnel: bool,
        llm_screening: bool,
        llm_transcription: bool,
        feedback: bool,
        todos: bool,
        events: bool,
    },
    /// Any other finding: nothing can run on the layer.
    Refused(Vec<Finding>),
}

/// Whether `finding` withholds event responses while leaving the rest of the
/// global layer admitted (`runner.runtime` lacks `Feature::StandingAgents`).
fn withholds_events(finding: &Finding) -> bool {
    finding.key == "runner.runtime" && finding.kind == FindingKind::RuntimeCapabilityMissing
}

/// The admission of a machine layer with findings `found`
/// (`project/instrukt/spec/feature/configuration/layered-configuration`).
fn admit_machine_layer(found: Vec<Finding>) -> MachineLayer {
    if found.is_empty() {
        MachineLayer::Admitted
    } else if found.iter().all(|f| {
        super::withholds_thread_retention(f)
            || super::withholds_backup(f)
            || super::withholds_tunnel(f)
            || super::withholds_llm(f)
            || super::withholds_feedback(f)
            || super::withholds_todos(f)
            || withholds_events(f)
    }) {
        let thread_retention = found.iter().any(super::withholds_thread_retention);
        let backup = found.iter().any(super::withholds_backup);
        let tunnel = found.iter().any(super::withholds_tunnel);
        let llm_screening = found.iter().any(super::withholds_llm_screening);
        let llm_transcription = found.iter().any(super::withholds_llm_transcription);
        let feedback = found.iter().any(super::withholds_feedback);
        let todos = found.iter().any(super::withholds_todos);
        let events = found.iter().any(withholds_events);
        MachineLayer::Withheld {
            findings: found,
            thread_retention,
            backup,
            tunnel,
            llm_screening,
            llm_transcription,
            feedback,
            todos,
            events,
        }
    } else {
        MachineLayer::Refused(found)
    }
}

/// The company home `name` as admitted, `None` when its folder holds no
/// document, or its findings. The settings judged are those of one read of
/// its `company.yaml`, and they are what is admitted. The secrets file is read once, and
/// that read is what validation and the admitted connectors resolve from.
fn admit_company(
    home: &Home,
    name: &ProjectSlug,
    agents: &Arc<Agents>,
    given: Given<'_>,
) -> Result<Option<(AdmittedCompany, Vec<Finding>)>, Vec<Finding>> {
    let dir = home.company_dir(name);
    let layer = Layer::company(name.clone());
    let document = layer.path(home);
    let loaded = read_committed_root_document_with_head(&dir, super::COMPANY_DOCUMENT)
        .and_then(|found| {
            found
                .map(|(head, doc)| Ok((head, inspected(&layer, &document, doc.value)?)))
                .transpose()
        })
        .map_err(|error| vec![unreadable(document.clone(), &error)])?;
    let Some((committed_head, value)) = loaded else {
        return Ok(None);
    };
    let secrets = SecretSnapshot::read(home, &SecretSource::Company(name.clone()));
    let given = Given {
        secrets: Some(&secrets),
        ..given
    };
    // Every finding the document has is reported together, the secrets it
    // references among them. Invalid `email`, `jailed_runtime`, `helpdesk`,
    // and `connectors.<name>.visitor_prerequisites` findings withhold only
    // their own capabilities without rejecting unrelated connectors, MCP
    // servers, or procedures (and allow a live reload to replace an older
    // healthy generation with a fail-closed withheld generation).
    let found = findings_given(home, &layer, &document, &value, given)
        .map_err(|error| vec![unreadable(document.clone(), &error)])?;
    let (withheld_findings, other_findings): (Vec<Finding>, Vec<Finding>) =
        found.into_iter().partition(|f| {
            withholds_email(f)
                || super::_jailed::withholds_jailed_runtime(f)
                || super::_helpdesk::withholds_helpdesk(f)
                || super::_email_responder::withholds_email_responders(f)
                || super::_inboxes::withholds_inboxes(f)
                || super::_connectors::withholds_visitor_admission(f)
        });
    if !other_findings.is_empty() {
        let mut all = other_findings;
        all.extend(withheld_findings);
        return Err(all);
    }
    let email_findings: Vec<Finding> = withheld_findings
        .iter()
        .filter(|f| withholds_email(f))
        .cloned()
        .collect();
    let jailed_runtime_findings: Vec<Finding> = withheld_findings
        .iter()
        .filter(|f| super::_jailed::withholds_jailed_runtime(f))
        .cloned()
        .collect();
    let helpdesk_findings: Vec<Finding> = withheld_findings
        .iter()
        .filter(|f| super::_helpdesk::withholds_helpdesk(f))
        .cloned()
        .collect();
    let email_responder_findings: Vec<Finding> = withheld_findings
        .iter()
        .filter(|f| super::_email_responder::withholds_email_responders(f))
        .cloned()
        .collect();
    let inbox_findings: Vec<Finding> = withheld_findings
        .iter()
        .filter(|f| super::_inboxes::withholds_inboxes(f))
        .cloned()
        .collect();
    let mut visitor_findings: BTreeMap<String, Vec<Finding>> = BTreeMap::new();
    for f in &withheld_findings {
        if super::_connectors::withholds_visitor_admission(f)
            && let Some(rest) = f.key.strip_prefix("connectors.")
            && let Some(conn_key) = rest.strip_suffix(".visitor_prerequisites")
        {
            visitor_findings
                .entry(conn_key.to_owned())
                .or_default()
                .push(f.clone());
        }
    }
    let email = super::_email::admit_company_email(&value, &email_findings, &secrets)
        .map_err(|error| vec![unreadable(document.clone(), &error)])?;
    let config = Configuration::company_from_value(home, name, &value)
        .map_err(|error| vec![unreadable(document.clone(), &error)])?
        .pinned(agents);
    let project_layer = Layer::Project(dir.clone());
    let project_document = project_layer.path(home);
    let project = read_committed_root_document(&dir, super::CONFIG_FILE_NAME)
        .and_then(|found| {
            found
                .map(|doc| {
                    super::_layer::inspected_over(
                        &project_layer,
                        &project_document,
                        doc.value,
                        given.global.flatten(),
                    )
                })
                .transpose()
        })
        .map_err(|error| vec![unreadable(project_document, &error)])?;
    let home_config = Configuration::from_layers(
        home,
        given.global.flatten().cloned(),
        project.map(|value| (dir.clone(), value)),
    )
    .map_err(|error| vec![unreadable(project_layer.path(home), &error)])?
    .pinned(agents);
    // Each connector as declared, and each secret reference its entry
    // makes, resolved from the same read of the secrets file validation used.
    let connectors = config
        .connectors()
        .map_err(|error| vec![unreadable(document.clone(), &error)])?;
    let timezone = config
        .timezone()
        .map_err(|error| vec![unreadable(document.clone(), &error)])?;
    let procedures = config
        .company_procedures()
        .map_err(|error| vec![unreadable(document.clone(), &error)])?;
    let jailed_runtime = if jailed_runtime_findings.is_empty() {
        config
            .jailed_runtime()
            .map_err(|error| vec![unreadable(document.clone(), &error)])?
    } else {
        None
    };
    let helpdesk = if helpdesk_findings.is_empty() {
        config
            .helpdesk()
            .map_err(|error| vec![unreadable(document.clone(), &error)])?
    } else {
        super::HelpdeskConfig::default()
    };
    let email_responders = if email_responder_findings.is_empty() {
        config
            .email_responders()
            .map_err(|error| vec![unreadable(document.clone(), &error)])?
    } else {
        Vec::new()
    };
    let inboxes = if inbox_findings.is_empty() {
        config
            .inboxes()
            .map_err(|error| vec![unreadable(document.clone(), &error)])?
    } else {
        Vec::new()
    };
    let mut resolved = std::collections::BTreeMap::new();
    for declared in &connectors {
        let Some(kind) = super::_connectors::declaration(&declared.kind) else {
            continue;
        };
        for field in kind.fields {
            if !matches!(field.rule, instrukt_connector::Rule::SecretReference { .. }) {
                continue;
            }
            if let Some(reference) = declared
                .entry
                .get(field.name)
                .and_then(Value::as_str)
                .filter(|t| super::is_secret_reference(t))
            {
                let secret = secrets
                    .resolve(reference)
                    .map_err(|error| vec![unreadable(document.clone(), &error)])?;
                resolved.insert(reference.to_owned(), secret);
            }
        }
    }
    Ok(Some((
        AdmittedCompany {
            name: name.clone(),
            config,
            home_config,
            dir,
            committed_head: Some(committed_head),
            connectors,
            timezone,
            procedures,
            email,
            jailed_runtime,
            jailed_runtime_findings,
            helpdesk,
            helpdesk_findings,
            email_responders,
            email_responder_findings,
            inboxes,
            inbox_findings,
            visitor_findings,
            secrets: AdmittedSecrets(resolved),
        },
        withheld_findings,
    )))
}

/// The published project of `record`, whose layer read `value` (`None`:
/// it has none), as admitted with the findings that withhold a module of
/// it, or why it is not admitted at all.
/// Machine-level admission gates applied to each published project.
#[derive(Debug, Clone, Copy)]
struct ProjectGates {
    todos_withheld: bool,
    events_active: bool,
    events_withheld: bool,
}

fn admit_project(
    home: &Home,
    record: &PublishedRecord,
    value: Option<Value>,
    agents: &Arc<Agents>,
    given: Given<'_>,
    gates: ProjectGates,
) -> Result<(AdmittedProject, Vec<Finding>), Finding> {
    let layer = Layer::Project(record.checkout.clone());
    let document = record.checkout.join(super::CONFIG_FILE_NAME);
    // The layer is judged as `config validate` judges it.
    let findings = match &value {
        Some(value) => findings_given(home, &layer, &document, value, given)
            .map_err(|error| unreadable(document.clone(), &error))?,
        None => Vec::new(),
    };
    let config = Configuration::from_layers(
        home,
        given.global.flatten().cloned(),
        value.map(|value| (record.checkout.clone(), value)),
    )
    .map_err(|error| unreadable(document.clone(), &error))?
    .pinned(agents);
    let on = |module| {
        config
            .module_enabled(module)
            .map_err(|error| unreadable(document.clone(), &error))
    };
    let switched = Modules {
        todos: on(Module::Todos)?,
        history: on(Module::History)?,
    };
    let Modules { todos, history } = switched.admitted(&findings);
    let todos = todos && !gates.todos_withheld;
    let has_no_company_identity = findings
        .iter()
        .any(|f| f.kind == FindingKind::NoCompanyIdentity);
    let events = gates.events_active && !gates.events_withheld && !has_no_company_identity;
    let review = events
        && config
            .review_automatic()
            .map_err(|error| unreadable(document.clone(), &error))?
        && !findings
            .iter()
            .any(|f| f.key == super::_review::REVIEW_AUTOMATIC_KEY);
    let contributor_intake = review
        && todos
        && config
            .review_contributor_intake()
            .map_err(|error| unreadable(document.clone(), &error))?
        && !findings
            .iter()
            .any(|f| f.key == super::_review::REVIEW_CONTRIBUTOR_INTAKE_KEY);
    let reclamation = !findings
        .iter()
        .any(super::_regenerable::withholds_reclamation);
    Ok((
        AdmittedProject {
            slug: record.project.clone(),
            checkout: record.checkout.clone(),
            config,
            switched: switched.todos || gates.events_active,
            todos,
            events,
            history,
            review,
            contributor_intake,
            reclamation,
        },
        findings,
    ))
}

/// The modules a project switches on, or has admitted on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Modules {
    todos: bool,
    history: bool,
}

impl Modules {
    /// What is admitted of these switches, given the layer's findings: a
    /// finding against a module (`modules.<module>`) withholds that module
    /// alone; a finding at `review.*`, `NoCompanyIdentity`, or `regenerable`
    /// withholds only its own capability; a layer that does not validate for
    /// any other reason withholds history, which reads every adopted project,
    /// and nothing else.
    fn admitted(self, findings: &[Finding]) -> Self {
        let against = |module: &str| {
            let key = format!("modules.{module}");
            findings
                .iter()
                .any(|f| f.key == key || f.key.starts_with(&format!("{key}.")))
        };
        let invalid = findings.iter().any(|f| {
            !f.key.starts_with("modules.")
                && !f.key.starts_with("review.")
                && f.kind != FindingKind::NoCompanyIdentity
                && !super::_regenerable::withholds_reclamation(f)
        });
        Self {
            todos: self.todos && !against("todos"),
            history: self.history && !against("history") && !invalid,
        }
    }
}

fn unreadable(document: PathBuf, error: &ConfigError) -> Finding {
    Finding {
        document,
        key: String::new(),
        kind: FindingKind::InvalidValue,
        message: error.to_string(),
        door: super::_error::FindingDoor::ConfigValidate,
    }
}

/// The generation every consumer of one runner takes. Replaced only whole.
#[derive(Debug, Clone)]
pub struct Current(Swap<Admitted>);

/// What offering a candidate to [`Current`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// The candidate is now the current generation.
    Replaced,
    /// The candidate was incomplete; the current generation stays in force.
    Kept,
}

impl Current {
    pub fn new(generation: Admitted) -> Self {
        Self(Swap::new(generation))
    }

    /// The generation in force now.
    pub fn get(&self) -> Arc<Admitted> {
        self.0.get()
    }

    /// Replaces the current generation with `candidate` when it is complete;
    /// leaves it otherwise.
    pub fn offer(&self, candidate: Candidate) -> Offer {
        self.0.offer(candidate.generation, candidate.complete)
    }
}

/// The generation a runner serves in its process, for its home.
static SERVED: RwLock<Option<(PathBuf, Current)>> = RwLock::new(None);

/// Serves `current` to every configuration and profile loader in this
/// process for `home`: from now on they answer its admitted values instead
/// of reading the files. A runner calls this once its first generation is
/// admitted.
pub fn serve(home: &Home, current: &Current) {
    let entry = Some((home.root().to_path_buf(), current.clone()));
    match SERVED.write() {
        Ok(mut served) => *served = entry,
        Err(poisoned) => *poisoned.into_inner() = entry,
    }
}

/// The generation served for `home` in this process, if any.
pub fn served(home: &Home) -> Option<Arc<Admitted>> {
    let served = match SERVED.read() {
        Ok(served) => served,
        Err(poisoned) => poisoned.into_inner(),
    };
    served
        .as_ref()
        .filter(|(root, _)| root == home.root())
        .map(|(_, current)| current.get())
}

/// A value shared by every holder, replaced only whole and only by a
/// complete successor.
#[derive(Debug)]
struct Swap<T>(Arc<RwLock<Arc<T>>>);

impl<T> Clone for Swap<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Swap<T> {
    fn new(value: T) -> Self {
        Self(Arc::new(RwLock::new(Arc::new(value))))
    }

    fn get(&self) -> Arc<T> {
        match self.0.read() {
            Ok(current) => Arc::clone(&current),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    fn offer(&self, next: T, complete: bool) -> Offer {
        if !complete {
            return Offer::Kept;
        }
        let next = Arc::new(next);
        match self.0.write() {
            Ok(mut current) => *current = next,
            Err(poisoned) => *poisoned.into_inner() = next,
        }
        Offer::Replaced
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(key: &str) -> Finding {
        Finding {
            document: PathBuf::from("instrukt.yaml"),
            key: key.into(),
            kind: FindingKind::InvalidValue,
            message: String::new(),
            door: crate::config::FindingDoor::ConfigValidate,
        }
    }

    #[test]
    fn a_finding_withholds_its_module_and_an_invalid_layer_withholds_history() {
        let switched = Modules {
            todos: true,
            history: true,
        };
        assert_eq!(switched.admitted(&[]), switched);
        // A layer that does not validate otherwise withholds history alone.
        assert_eq!(
            switched.admitted(&[finding("board")]),
            Modules {
                todos: true,
                history: false,
            }
        );
        // A finding at automatic review withholds no module.
        assert_eq!(switched.admitted(&[finding("review.automatic")]), switched);
        assert_eq!(
            switched.admitted(&[finding("modules.todos")]),
            Modules {
                todos: false,
                history: true,
            }
        );
    }

    #[test]
    fn an_old_shape_company_layer_loads_with_its_event_responses_withheld() {
        // A company layer of the shape written before the company identity:
        // a company repository with no `company_name`.
        let old: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nproject: company-acme\ncompany_repository: true\nmodules: {{todos: false}}\nreview: {{automatic: true}}\n",
            super::super::PROJECT_SCHEMA_VERSION
        ))
        .unwrap();
        let findings: Vec<Finding> =
            super::super::_validate::judge(&old, super::super::LayerKind::Project, None, None)
                .into_iter()
                .map(|f| f.into_finding(PathBuf::from("instrukt.yaml")))
                .collect();
        assert_eq!(
            findings
                .iter()
                .map(|f| (f.key.as_str(), f.kind))
                .collect::<Vec<_>>(),
            vec![("company_name", FindingKind::NoCompanyIdentity)]
        );
        // NoCompanyIdentity does not invalidate history on Modules::admitted.
        let switched = Modules {
            todos: false,
            history: true,
        };
        assert_eq!(
            switched.admitted(&findings),
            Modules {
                todos: false,
                history: true,
            }
        );
    }

    /// A finding that the selected runtime cannot carry the retention window.
    fn retention_capability() -> Finding {
        Finding {
            kind: FindingKind::RuntimeCapabilityMissing,
            ..finding("runner.purge_finished_after")
        }
    }

    #[test]
    fn a_machine_layer_without_findings_is_admitted() {
        assert_eq!(admit_machine_layer(Vec::new()), MachineLayer::Admitted);
    }

    #[test]
    fn a_machine_layer_whose_only_finding_withholds_retention_is_admitted_with_it_withheld() {
        assert_eq!(
            admit_machine_layer(vec![retention_capability()]),
            MachineLayer::Withheld {
                findings: vec![retention_capability()],
                thread_retention: true,
                backup: false,
                llm_screening: false,
                llm_transcription: false,
                feedback: false,
                todos: false,
                events: false,
                tunnel: false,
            }
        );
    }

    #[test]
    fn a_machine_layer_with_backup_findings_only_withholds_backup_alone() {
        let backup_finding = finding("backup.endpoint");
        assert_eq!(
            admit_machine_layer(vec![backup_finding.clone()]),
            MachineLayer::Withheld {
                findings: vec![backup_finding.clone()],
                thread_retention: false,
                backup: true,
                llm_screening: false,
                llm_transcription: false,
                feedback: false,
                todos: false,
                events: false,
                tunnel: false,
            }
        );
        assert_eq!(
            admit_machine_layer(vec![retention_capability(), backup_finding.clone()]),
            MachineLayer::Withheld {
                findings: vec![retention_capability(), backup_finding],
                thread_retention: true,
                backup: true,
                llm_screening: false,
                llm_transcription: false,
                feedback: false,
                todos: false,
                events: false,
                tunnel: false,
            }
        );
    }

    #[test]
    fn a_machine_layer_with_llm_findings_only_withholds_the_affected_purpose() {
        let screening_finding = finding("llm.screening.url");
        assert_eq!(
            admit_machine_layer(vec![screening_finding.clone()]),
            MachineLayer::Withheld {
                findings: vec![screening_finding],
                thread_retention: false,
                backup: false,
                llm_screening: true,
                llm_transcription: false,
                feedback: false,
                todos: false,
                events: false,
                tunnel: false,
            }
        );
        let transcription_finding = finding("llm.transcription.url");
        assert_eq!(
            admit_machine_layer(vec![transcription_finding.clone()]),
            MachineLayer::Withheld {
                findings: vec![transcription_finding],
                thread_retention: false,
                backup: false,
                llm_screening: false,
                llm_transcription: true,
                feedback: false,
                todos: false,
                events: false,
                tunnel: false,
            }
        );
        let root_finding = finding("llm");
        assert_eq!(
            admit_machine_layer(vec![root_finding.clone()]),
            MachineLayer::Withheld {
                findings: vec![root_finding],
                thread_retention: false,
                backup: false,
                llm_screening: true,
                llm_transcription: true,
                feedback: false,
                todos: false,
                events: false,
                tunnel: false,
            }
        );
    }

    #[test]
    fn a_machine_layer_with_todos_need_screening_only_withholds_todos() {
        let todos_finding = Finding {
            kind: FindingKind::TodosNeedScreening,
            ..finding("modules.todos")
        };
        assert_eq!(
            admit_machine_layer(vec![todos_finding.clone()]),
            MachineLayer::Withheld {
                findings: vec![todos_finding],
                thread_retention: false,
                backup: false,
                llm_screening: false,
                llm_transcription: false,
                feedback: false,
                todos: true,
                events: false,
                tunnel: false,
            }
        );
    }

    #[test]
    fn a_machine_layer_with_runtime_standing_agents_capability_missing_withholds_events_alone() {
        let events_finding = Finding {
            kind: FindingKind::RuntimeCapabilityMissing,
            ..finding("runner.runtime")
        };
        assert_eq!(
            admit_machine_layer(vec![events_finding.clone()]),
            MachineLayer::Withheld {
                findings: vec![events_finding],
                thread_retention: false,
                backup: false,
                llm_screening: false,
                llm_transcription: false,
                feedback: false,
                todos: false,
                events: true,
                tunnel: false,
            }
        );
    }

    #[test]
    fn a_machine_layer_with_tunnel_findings_only_withholds_tunnel_alone() {
        let tunnel_finding = finding("ingress.tunnel.token");
        assert_eq!(
            admit_machine_layer(vec![tunnel_finding.clone()]),
            MachineLayer::Withheld {
                findings: vec![tunnel_finding],
                thread_retention: false,
                backup: false,
                llm_screening: false,
                llm_transcription: false,
                feedback: false,
                todos: false,
                events: false,
                tunnel: true,
            }
        );
    }

    #[test]
    fn admit_project_respects_todos_and_events_gates() {
        let dir = scratch("admit-project-gates");
        let home = Home::at_user_home(dir.join("home"));
        let checkout = dir.join("bare");
        std::fs::create_dir_all(&checkout).unwrap();
        let global: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\n",
            super::super::GLOBAL_SCHEMA_VERSION
        ))
        .unwrap();
        let project_doc: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nproject: bare\ngithub: {{repository: acme/bare}}\n",
            super::super::PROJECT_SCHEMA_VERSION
        ))
        .unwrap();
        let agents = Arc::new(Agents::from_documents(None).unwrap());
        let record = PublishedRecord {
            project: ProjectSlug::parse("bare").unwrap(),
            checkout,
            commit: crate::ids::CommitSha::parse("0123456789abcdef0123456789abcdef01234567")
                .unwrap(),
            remote: None,
        };
        let given = Given {
            global: Some(Some(&global)),
            agents: Some(&agents),
            projects: None,
            secrets: None,
            admit_routes_separately: false,
            skip_procedure_publication_check: false,
        };
        let (admitted, _) = admit_project(
            &home,
            &record,
            Some(project_doc.clone()),
            &agents,
            given,
            ProjectGates {
                todos_withheld: true,
                events_active: true,
                events_withheld: true,
            },
        )
        .unwrap();
        assert!(admitted.switched);
        assert!(!admitted.todos);
        assert!(!admitted.events);
        assert!(admitted.history);
        let (admitted_open, _) = admit_project(
            &home,
            &record,
            Some(project_doc),
            &agents,
            given,
            ProjectGates {
                todos_withheld: false,
                events_active: true,
                events_withheld: false,
            },
        )
        .unwrap();
        assert!(admitted_open.events);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_machine_layer_with_llm_and_other_finding_is_refused() {
        let llm_finding = finding("llm.screening.url");
        let other_finding = finding("ticks");
        assert_eq!(
            admit_machine_layer(vec![llm_finding.clone(), other_finding.clone()]),
            MachineLayer::Refused(vec![llm_finding, other_finding])
        );
    }

    #[test]
    fn a_machine_layer_with_any_other_finding_beside_it_is_refused() {
        let shape = finding("runner.purge_finished_after");
        assert_eq!(
            admit_machine_layer(vec![retention_capability(), shape.clone()]),
            MachineLayer::Refused(vec![retention_capability(), shape])
        );
    }

    #[test]
    fn a_finding_at_the_regenerable_declaration_withholds_no_module() {
        let switched = Modules {
            todos: true,
            history: true,
        };
        assert_eq!(
            switched.admitted(&[finding(super::super::REGENERABLE_KEY)]),
            switched
        );
    }

    /// A generation with nothing in it but whether events are active.
    fn generation(events_active: bool) -> Admitted {
        let home = Home::at_user_home(PathBuf::from("/nonexistent"));
        let agents = Arc::new(Agents::from_documents(None).unwrap());
        Admitted {
            global: Configuration::from_layers(&home, None, None).unwrap(),
            global_layer: None,
            agents,
            companies: Vec::new(),
            projects: Vec::new(),
            conversation_routes: BTreeMap::new(),
            thread_retention: None,
            backup_withheld: false,
            tunnel_withheld: false,
            llm_screening_withheld: false,
            llm_transcription_withheld: false,
            llm_transcription: LlmAdmission::Unconfigured,
            feedback_withheld: false,
            todos_withheld: false,
            events_active,
            events_withheld: false,
        }
    }

    #[test]
    fn an_incomplete_candidate_leaves_the_current_generation_for_every_holder() {
        let current = Current::new(generation(false));
        let holder = current.clone();
        let incomplete = Candidate {
            generation: generation(true),
            findings: Vec::new(),
            complete: false,
        };
        assert_eq!(current.offer(incomplete), Offer::Kept);
        assert!(!holder.get().events_admitted());
        let complete = Candidate {
            generation: generation(true),
            findings: Vec::new(),
            complete: true,
        };
        assert_eq!(current.offer(complete), Offer::Replaced);
        assert!(holder.get().events_admitted());
    }

    #[test]
    fn the_machines_history_switch_is_global_only() {
        let home = Home::at_user_home(PathBuf::from("/nonexistent"));
        let on: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nmodules: {{history: true}}\n",
            super::super::GLOBAL_SCHEMA_VERSION
        ))
        .unwrap();
        let off: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nmodules: {{history: false}}\n",
            super::super::GLOBAL_SCHEMA_VERSION
        ))
        .unwrap();
        let with_machine = |machine: Value| Admitted {
            global: Configuration::from_layers(&home, Some(machine.clone()), None).unwrap(),
            global_layer: Some(machine),
            ..generation(false)
        };
        assert!(with_machine(on).history_enabled().unwrap());
        assert!(!with_machine(off).history_enabled().unwrap());
    }

    #[test]
    fn admitted_load_withholds_events_non_blockingly_when_runner_runtime_lacks_nats() {
        crate::config::_runtime::install_fixture();
        let dir = scratch("events-need-transport");
        let home = Home::at_user_home(dir.clone()).opened(crate::home::Opening::Diagnostic);
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(
            home.global_config(),
            format!(
                "schema_version: {}\nrunner: {{runtime: t3}}\n",
                super::super::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let candidate = Admitted::load(&home).unwrap();
        assert!(candidate.complete);
        assert!(!candidate.generation.events_admitted());
        assert!(candidate.generation.events_withheld());
        assert!(candidate.findings.iter().any(|f| {
            f.key == super::super::NATS_KEY && f.kind == FindingKind::EventsNeedTransport
        }));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A directory of its own for one test, emptied.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("instrukt-admitted-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_machine_layer_admitted_is_the_one_validated_though_its_file_changes_meanwhile() {
        use std::io::Write as _;
        crate::config::_runtime::install_fixture();
        let dir = scratch("read-once");
        let home = Home::at_user_home(dir.clone()).opened(crate::home::Opening::Diagnostic);
        let machine = home.global_config();
        std::fs::create_dir_all(machine.parent().unwrap()).unwrap();
        let schema = super::super::GLOBAL_SCHEMA_VERSION;
        std::fs::write(
            &machine,
            format!(
                "schema_version: {schema}\nrunner: {{runtime: t3}}\nnats:\n  local:\n    url: nats://127.0.0.1:4222\n"
            ),
        )
        .unwrap();
        // agents.yaml is a FIFO: admission, having read the machine layer,
        // waits on it until the writer below has replaced the machine layer
        // with an invalid one.
        let agents = home.agents_file();
        let made = std::process::Command::new("mkfifo")
            .arg(&agents)
            .status()
            .unwrap();
        assert!(made.success());
        let writer = {
            let (machine, agents) = (machine.clone(), agents.clone());
            std::thread::spawn(move || {
                let mut fifo = std::fs::OpenOptions::new()
                    .write(true)
                    .open(&agents)
                    .unwrap();
                let next = machine.with_extension("next");
                std::fs::write(
                    &next,
                    format!("schema_version: {schema}\nrunner: {{runtime: unknown-runtime}}\n"),
                )
                .unwrap();
                std::fs::rename(&next, &machine).unwrap();
                fifo.write_all(super::super::SHIPPED_AGENTS.as_bytes())
                    .unwrap();
            })
        };
        let candidate = Admitted::load(&home).unwrap();
        writer.join().unwrap();
        assert!(candidate.complete);
        assert!(candidate.findings.is_empty());
        assert_eq!(
            candidate
                .generation
                .global()
                .runner_runtime()
                .unwrap()
                .name(),
            "t3"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn commit_files(dir: &std::path::Path, files: &[(&str, &str)], message: &str) {
        if !dir.join(".git").exists() {
            crate::git::run_test_isolated(dir, ["init", "--quiet", "--initial-branch=main"])
                .unwrap();
        }
        for (name, content) in files {
            std::fs::write(dir.join(name), content).unwrap();
            crate::git::run_test_isolated(dir, ["add", *name]).unwrap();
        }
        crate::git::run_test_isolated(dir, ["commit", "--quiet", "-m", message]).unwrap();
    }

    #[test]
    fn a_company_home_directory_is_served_its_admitted_configuration() {
        let dir = scratch("company-home");
        let home = Home::at_user_home(dir.clone());
        let company = ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        let document = company_dir.join(super::super::COMPANY_DOCUMENT);
        commit_files(
            &company_dir,
            &[(
                super::super::COMPANY_DOCUMENT,
                &format!(
                    "schema_version: {}\ncompany: acme\nprofiles: [antigravity]\n",
                    super::super::COMPANY_SCHEMA_VERSION
                ),
            )],
            "init company",
        );
        let candidate = Admitted::load(&home).unwrap();
        assert!(candidate.complete, "{:?}", candidate.findings);
        let current = Current::new(candidate.generation);
        serve(&home, &current);
        // The company's document becomes unparseable after admission: a
        // caller in its home directory, as a start prepared there without
        // profiles, is answered from the admitted generation.
        std::fs::write(&document, "schema_version: [\n").unwrap();
        let served = Configuration::load(&home, Some(&company_dir));
        assert!(served.is_ok_and(|config| config.agents().is_ok()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn admitted_withholds_company_connectors_without_global_nats_leaving_other_state_complete() {
        use std::os::unix::fs::PermissionsExt as _;
        crate::config::_connectors::install_fixture();
        let dir = scratch("company-nats-withhold");
        let home = Home::at_user_home(dir.clone());
        let company = ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        let secrets = home.company_secrets_file(&company);
        std::fs::write(&secrets, "SLACK_APP=xapp-1\nSLACK_BOT=xoxb-1\n").unwrap();
        std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
        commit_files(
            &company_dir,
            &[(
                super::super::COMPANY_DOCUMENT,
                &format!(
                    "schema_version: {}\ncompany: acme\nconnectors:\n  slack:\n    kind: slack\n    handle: '@acme'\n    app_token: '${{SLACK_APP}}'\n    bot_token: '${{SLACK_BOT}}'\n",
                    super::super::COMPANY_SCHEMA_VERSION
                ),
            )],
            "init company",
        );

        let candidate = Admitted::load(&home).unwrap();
        assert!(candidate.complete, "{:?}", candidate.findings);
        assert!(
            candidate
                .findings
                .iter()
                .any(|f| f.kind == FindingKind::ConnectorsNeedTransport && f.key == "connectors"),
            "expected ConnectorsNeedTransport finding, got: {:?}",
            candidate.findings
        );
        let admitted_company = candidate
            .generation
            .company(&company)
            .expect("company itself remains admitted");
        assert!(
            admitted_company.connectors.is_empty(),
            "connectors must be withheld when global nats is absent"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn contributor_intake_without_todos_reports_finding_and_withholds_intake() {
        crate::config::_runtime::install_fixture();
        let dir = scratch("intake-no-todos");
        let home = Home::at_user_home(dir.join("home"));
        let checkout = dir.join("demo");
        std::fs::create_dir_all(&checkout).unwrap();
        let global: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nnats:\n  url: nats://127.0.0.1:4222\nllm:\n  screening:\n    - url: http://127.0.0.1:8080/v1\n      model: plain-model\n",
            super::super::GLOBAL_SCHEMA_VERSION
        ))
        .unwrap();
        let project_no_todos: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nproject: demo\nmodules: {{todos: false}}\ngithub: {{repository: acme/demo}}\nreview: {{automatic: true, contributor_intake: true}}\n",
            super::super::PROJECT_SCHEMA_VERSION
        ))
        .unwrap();
        let agents = Arc::new(Agents::from_documents(None).unwrap());
        let record = PublishedRecord {
            project: ProjectSlug::parse("demo").unwrap(),
            checkout,
            commit: crate::ids::CommitSha::parse("0123456789abcdef0123456789abcdef01234567")
                .unwrap(),
            remote: None,
        };
        let given = Given {
            global: Some(Some(&global)),
            agents: Some(&agents),
            projects: None,
            secrets: None,
            admit_routes_separately: false,
            skip_procedure_publication_check: false,
        };
        let (admitted_no_todos, findings) = admit_project(
            &home,
            &record,
            Some(project_no_todos),
            &agents,
            given,
            ProjectGates {
                todos_withheld: false,
                events_active: true,
                events_withheld: false,
            },
        )
        .unwrap();
        assert!(
            findings
                .iter()
                .any(|f| f.key == "review.contributor_intake"),
            "missing modules.todos must report finding at review.contributor_intake; got: {findings:?}"
        );
        assert!(
            !admitted_no_todos.contributor_intake,
            "contributor_intake must be withheld when modules.todos is omitted/off"
        );

        let project_with_todos: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nproject: demo\nmodules: {{todos: true}}\ngithub: {{repository: acme/demo}}\nreview: {{automatic: true, contributor_intake: true}}\n",
            super::super::PROJECT_SCHEMA_VERSION
        ))
        .unwrap();
        let (admitted_withheld_todos, _) = admit_project(
            &home,
            &record,
            Some(project_with_todos),
            &agents,
            given,
            ProjectGates {
                todos_withheld: true,
                events_active: true,
                events_withheld: false,
            },
        )
        .unwrap();
        assert!(
            !admitted_withheld_todos.contributor_intake,
            "contributor_intake must be withheld when todos gate is withheld"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
