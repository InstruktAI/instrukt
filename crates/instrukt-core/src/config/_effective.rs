//! The effective configuration: defaults, the global layer and the project
//! layer applied over it, read by dotted path with interpolation and
//! through typed accessors for the keys other contexts read.

use std::path::{Path, PathBuf};

use serde_yaml_ng::Value;

use super::_error::ConfigError;
use super::_features::{self, Feature, Unavailable};
use super::_interpolate::{Interpolator, Mode};
use super::_layer::{Layer, read_project_usable, read_usable};
use super::_merge::overlay;
use super::_module::Module;
use super::_regenerable::{REGENERABLE_KEY, RegenerablePath};
use super::_runtime::{Env, RuntimeDeclaration, resolve_runtime, runtime_declarations};
use super::_schema::{self, DEFAULT_GITHUB_API_URL, LayerKind};
use crate::home::Home;
use crate::ids::{DomainName, ProjectSlug};

/// Why the runner watches a ref (`events.watch`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WatchPurpose {
    /// An upstream repository ref (`runner.upstream_changed` on subsequent revisions).
    #[default]
    Upstream,
    /// A remote integration branch (`runner.branch_submitted` on first observation
    /// and subsequent revisions not already contained in canonical main).
    Integration,
}

/// A ref the runner watches (`events.watch`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchedRef {
    pub remote: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    #[serde(default)]
    pub purpose: WatchPurpose,
}

use super::_notify::{Notify, parse_notify};

/// A defaults-only project view with no machine, home or write capability.
#[derive(Debug, Clone)]
pub struct OfflineDefaults {
    value: Value,
}

impl OfflineDefaults {
    /// Shipped defaults with an optional project layer, inspected in memory.
    pub fn from_project_bytes(bytes: Option<&[u8]>) -> Result<Self, ConfigError> {
        let project = bytes
            .map(super::_layer::inspect_project_bytes)
            .transpose()?;
        Ok(Self {
            value: effective_value(None, project.as_ref())?,
        })
    }

    /// The same redacted, interpolated lookup as live configuration.
    pub fn get(&self, path: Option<&str>, env: &Env) -> Result<Value, ConfigError> {
        lookup(&self.value, path, env)
    }
}

/// Redaction and interpolation for every configuration read capability.
fn lookup(value: &Value, path: Option<&str>, env: &Env) -> Result<Value, ConfigError> {
    let mut value = value.clone();
    super::_nats::redact(&mut value);
    super::_webhooks::redact(&mut value);
    super::_conversation_routes::redact(&mut value);
    super::_backup::redact(&mut value);
    super::_tunnel::redact(&mut value);
    super::_llm::redact(&mut value);
    super::_feedback::redact(&mut value);
    super::_email::redact(&mut value);
    super::_jailed::redact(&mut value);
    if let Some(apps) = value
        .get_mut("github")
        .and_then(|g| g.get_mut("apps"))
        .and_then(Value::as_mapping_mut)
    {
        for app in apps.values_mut() {
            if let Some(key) = app.get_mut("private_key")
                && !key.as_str().is_some_and(super::is_secret_reference)
            {
                *key = Value::String("<protected-file reference>".into());
            }
        }
    }
    Interpolator::new(&value, Mode::Expand(env)).get(path)
}

/// The configuration a caller reads: the global layer with the project
/// layer applied over it inside a project, the global layer alone
/// elsewhere. Keys a layer does not permit are not read from it; unset
/// keys answer their defaults.
#[derive(Debug, Clone)]
pub struct Configuration {
    value: Value,
    project_root: Option<PathBuf>,
    project_value: Option<Value>,
    home: Home,
    /// The agent profiles of the admitted generation this configuration
    /// belongs to; read from `agents.yaml` when it belongs to none.
    agents: Option<std::sync::Arc<super::Agents>>,
}

impl Configuration {
    /// The effective configuration for a caller in the repository rooted at
    /// `repo_root` (the global layer alone when `None`, or when that
    /// repository has no project layer).
    ///
    /// In a runner serving its admitted generation, the machine layer and a
    /// published project's layer are the admitted ones; any other
    /// repository's layer is read from its file and combined with the
    /// admitted machine layer.
    pub fn load(home: &Home, repo_root: Option<&Path>) -> Result<Self, ConfigError> {
        if let Some(admitted) = super::_admitted::served(home) {
            if let Some(config) = admitted.layer(repo_root) {
                return Ok(config.clone());
            }
            let project = match repo_root {
                Some(root) => read_project_usable(home, root, admitted.global_layer())?,
                None => None,
            };
            let project = project
                .zip(repo_root)
                .map(|(value, root)| (root.to_path_buf(), value));
            let config = Self::from_layers(home, admitted.global_layer().cloned(), project)?;
            return Ok(config.pinned(&admitted.shared_agents()));
        }
        Self::load_from_files(home, repo_root)
    }

    /// As [`Self::load`], from the files as they are now, also in a runner
    /// that serves its admitted generation.
    pub fn load_from_files(home: &Home, repo_root: Option<&Path>) -> Result<Self, ConfigError> {
        let global = read_usable(home, &Layer::Global)?;
        let project = match repo_root {
            Some(root) => read_project_usable(home, root, global.as_ref())?,
            None => None,
        };
        let project = project
            .zip(repo_root)
            .map(|(value, root)| (root.to_path_buf(), value));
        Self::from_layers(home, global, project)
    }

    /// The effective configuration of the global layer `global` and the
    /// project layer `project` (its repository root and value), as read.
    pub(crate) fn from_layers(
        home: &Home,
        global: Option<Value>,
        project: Option<(PathBuf, Value)>,
    ) -> Result<Self, ConfigError> {
        let (project_root, project) = project.unzip();
        let mut config = Self::from_value(
            effective_value(global.as_ref(), project.as_ref())?,
            project_root,
            home.clone(),
        );
        config.project_value = project;
        Ok(config)
    }

    /// The effective configuration for a caller whose working directory is
    /// `dir`: the project layer of the repository containing it, if any.
    pub fn load_at(home: &Home, dir: &Path) -> Result<Self, ConfigError> {
        let root = crate::git::worktree_root(dir)?;
        Self::load(home, root.as_deref())
    }

    /// The global layer alone (`--global`).
    pub fn load_global(home: &Home) -> Result<Self, ConfigError> {
        Self::load(home, None)
    }

    /// A company home's document alone (`--company <name>`): it combines
    /// with no layer and answers no defaults. A home whose document is
    /// absent, or names another company, is not a company and is refused.
    ///
    /// In a runner serving its admitted generation, only an admitted company
    /// home is one, as it was admitted.
    pub fn load_company(home: &Home, name: &ProjectSlug) -> Result<Self, ConfigError> {
        Self::load_company_layer(home, &Layer::company(name.clone()))
    }

    /// Loads a company settings document from `layer` (either the primary
    /// company home or a linked worktree of that company's repository).
    pub fn load_company_layer(home: &Home, layer: &Layer) -> Result<Self, ConfigError> {
        let Layer::Company { name, checkout } = layer else {
            return Err(ConfigError::InvalidValue {
                key: "company".into(),
                message: "expected a company configuration layer".into(),
            });
        };
        if checkout.is_none()
            && let Some(admitted) = super::_admitted::served(home)
        {
            if let Some(company) = admitted.company(name) {
                return Ok(company.config.clone());
            }
            // A home the runner did not admit is refused as its file refuses
            // it; one its file would serve waits for the next wake to admit it.
            let path = layer.path(home);
            let Some(value) = read_usable(home, layer)? else {
                return Err(ConfigError::NoLayer {
                    path,
                    door: layer.init_door(),
                });
            };
            Self::company_from_value(home, name, &value)?;
            return Err(ConfigError::NotACompany {
                dir: home.company_dir(name),
                finding: "not admitted by the running runner yet; its next wake admits it".into(),
            });
        }
        Self::read_company_layer(home, name, layer)
    }

    /// As [`Self::load_company`], from the file as it is now, also in a
    /// runner that serves its admitted generation.
    pub fn load_company_from_file(home: &Home, name: &ProjectSlug) -> Result<Self, ConfigError> {
        Self::read_company_layer(home, name, &Layer::company(name.clone()))
    }

    fn read_company_layer(
        home: &Home,
        name: &ProjectSlug,
        layer: &Layer,
    ) -> Result<Self, ConfigError> {
        let path = layer.path(home);
        let Some(value) = read_usable(home, layer)? else {
            return Err(ConfigError::NoLayer {
                path,
                door: layer.init_door(),
            });
        };
        Self::company_from_value(home, name, &value)
    }

    /// The company home `name`'s document `value`, as read, as its
    /// configuration; refused when it is no valid company document.
    pub(crate) fn company_from_value(
        home: &Home,
        name: &ProjectSlug,
        value: &Value,
    ) -> Result<Self, ConfigError> {
        // Only a valid settings document makes its folder a company: the
        // schema and the identity are judged together, here, for every
        // consumer that serves or executes for the company. Structural `email`
        // findings withhold only outbound email admission (`UC-CH13`) and must
        // never invalidate unrelated company capabilities (`mcp`, listing,
        // connectors, `config get`, `secrets set`).
        let mut findings = _schema::check(value, LayerKind::Company);
        findings.extend(super::_validate::company_identity(name, value));
        findings.retain(|finding| {
            !super::_email::is_email_key(&finding.key)
                && !super::_jailed::is_jailed_runtime_key(&finding.key)
                && !super::_helpdesk::is_helpdesk_key(&finding.key)
        });
        if !findings.is_empty() {
            return Err(ConfigError::NotACompany {
                dir: home.company_dir(name),
                finding: findings
                    .iter()
                    .map(|finding| format!("{}: {}", finding.key, finding.message))
                    .collect::<Vec<_>>()
                    .join("; "),
            });
        }
        Ok(Self::from_value(
            _schema::permitted(value, LayerKind::Company),
            None,
            home.clone(),
        ))
    }

    fn from_value(value: Value, project_root: Option<PathBuf>, home: Home) -> Self {
        Self {
            value,
            project_root,
            project_value: None,
            home,
            agents: None,
        }
    }

    /// This configuration as part of an admitted generation, whose agent
    /// profiles it answers instead of reading `agents.yaml`.
    pub(super) fn pinned(mut self, agents: &std::sync::Arc<super::Agents>) -> Self {
        self.agents = Some(std::sync::Arc::clone(agents));
        self
    }

    /// The root of the repository whose project layer takes part, if any.
    pub fn project_root(&self) -> Option<&Path> {
        self.project_root.as_deref()
    }

    /// When the loaded project layer declares `company_repository: true` with a
    /// `company-<key>` project slug, returns that company key (`<key>`).
    pub fn company_repository_key(&self) -> Option<ProjectSlug> {
        let project = self.project_value.as_ref()?;
        if project.get("company_repository").and_then(Value::as_bool) != Some(true) {
            return None;
        }
        let slug = project
            .get("project")
            .and_then(Value::as_str)
            .and_then(|s| ProjectSlug::parse(s).ok())?;
        super::_identity::company_key_from_repository(&slug)
    }

    /// The value at dotted `path` (the whole configuration when `None`),
    /// interpolated in `env`. Transport, GitHub App, and home backup
    /// credentials are masked before expansion; typed accessors resolve them
    /// for I/O. `runtime.session_id` uses the selected adapter.
    pub fn get(&self, path: Option<&str>, env: &Env) -> Result<Value, ConfigError> {
        lookup(&self.value, path, env)
    }

    /// Read machine-owned home backup settings, resolving credential references
    /// from `<selected INSTRUKT_HOME>/secrets.env` solely for I/O.
    pub fn backup(&self) -> Result<Option<super::BackupConfig>, ConfigError> {
        super::_backup::from_effective(&self.home, &self.value)
    }

    /// Read machine-owned capability-free screening LLM endpoints in declared
    /// failover order, resolving every optional `${NAME}` API key from
    /// `<selected INSTRUKT_HOME>/secrets.env`.
    pub fn llm_screening(&self) -> Result<Option<super::LlmEndpoints>, ConfigError> {
        super::_llm::from_effective(&self.home, &self.value)
    }

    /// Read machine-owned audio transcription LLM endpoint settings,
    /// resolving any optional `${NAME}` API key from `<selected INSTRUKT_HOME>/secrets.env`.
    pub fn llm_transcription(&self) -> Result<Option<super::LlmEndpointConfig>, ConfigError> {
        super::_llm::from_effective_transcription(&self.home, &self.value)
    }

    fn recorded_path(home: &Home, project: &ProjectSlug) -> PathBuf {
        home.state_dir()
            .join("configuration")
            .join(format!("{project}.yaml"))
    }
    /// Retain desired project settings for inspection without reopening its checkout.
    pub fn record_project(
        &self,
        project: &ProjectSlug,
        repository: Option<&str>,
    ) -> Result<(), ConfigError> {
        let path = Self::recorded_path(&self.home, project);
        let value = self
            .project_value
            .as_ref()
            .ok_or_else(|| invalid("project", "no project layer to retain"))?
            .clone();
        let mut value = value;
        if let Some(repository) = repository {
            value["github"]["repository"] = Value::String(repository.into());
        }
        let text = super::render_yaml(&value).map_err(|source| ConfigError::Render {
            path: path.clone(),
            source,
        })?;
        use std::os::unix::fs::PermissionsExt;
        crate::fsx::atomic_write_with_permissions(
            &path,
            text.as_bytes(),
            std::fs::Permissions::from_mode(0o600),
        )?;
        Ok(())
    }
    pub fn load_recorded_project(
        home: &Home,
        project: &ProjectSlug,
        checkout: &Path,
    ) -> Result<Self, ConfigError> {
        let path = Self::recorded_path(home, project);
        let Some(document) = super::_layer::read(&path)? else {
            return Err(ConfigError::InvalidValue {
                key: project.to_string(),
                message: format!(
                    "{} has no retained desired configuration; run instrukt install to record it",
                    path.display()
                ),
            });
        };
        let global = read_usable(home, &Layer::Global)?;
        let value = super::_layer::inspected_over(
            &Layer::Project(checkout.into()),
            &path,
            document.value,
            global.as_ref(),
        )?;
        let mut config = Self::from_value(
            effective_value(global.as_ref(), Some(&value))?,
            Some(checkout.into()),
            home.clone(),
        );
        config.project_value = Some(value);
        Ok(config)
    }

    /// A company document's member list.
    pub fn members(&self) -> Result<super::Members, ConfigError> {
        super::_company::members(self.value.get("members"))
    }

    /// A company home's `profiles`: the order its sessions are started on,
    /// in place of the machine-wide one. `None` when it names none; an
    /// empty list orders no session.
    pub fn profiles(&self) -> Result<Option<Vec<crate::ids::ProfileName>>, ConfigError> {
        let Some(value) = self.value.get("profiles") else {
            return Ok(None);
        };
        let names = value
            .as_sequence()
            .ok_or_else(|| invalid("profiles", "expected a list of profile names"))?
            .iter()
            .map(|name| {
                name.as_str()
                    .and_then(|name| crate::ids::ProfileName::parse(name).ok())
                    .ok_or_else(|| invalid("profiles", "expected a list of profile names"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if names.is_empty() {
            return Err(invalid("profiles", super::_company::EMPTY_PROFILES));
        }
        Ok(Some(names))
    }

    /// The MCP servers this document declares, judged as a document of
    /// `layer` declares them: the global layer or a company home.
    pub fn mcp_servers(
        &self,
        layer: LayerKind,
    ) -> Result<std::collections::BTreeMap<ProjectSlug, super::McpServer>, ConfigError> {
        super::_mcp::servers(self.value.get("mcp"), layer)
    }

    /// Reusable host-level OAuth clients declared under global `mcp_clients`.
    pub fn mcp_clients(
        &self,
    ) -> Result<std::collections::BTreeMap<ProjectSlug, super::McpClient>, ConfigError> {
        super::_mcp::clients(self.value.get("mcp_clients"))
    }

    /// The configured `ingress.url`, trimmed without a trailing slash.
    pub fn ingress_url(&self) -> Result<Option<String>, ConfigError> {
        let Some(url) = self.str_at(&["ingress", "url"])? else {
            return Ok(None);
        };
        let trimmed = url.trim().trim_end_matches('/');
        if !super::_webhooks::ingress_url_admitted(trimmed) {
            return Err(invalid(
                "ingress.url",
                "expected an absolute https address (or loopback http address) without credentials, query or fragment",
            ));
        }
        Ok(Some(trimmed.to_owned()))
    }

    /// The connectors a company document declares, each as declared,
    /// references unresolved; none when it declares none.
    pub fn connectors(&self) -> Result<Vec<super::DeclaredConnector>, ConfigError> {
        super::_company::connectors(self.value.get("connectors"))
    }

    /// The optional IANA timezone identifier declared by a company document.
    pub fn timezone(&self) -> Result<Option<String>, ConfigError> {
        super::_company::timezone(self.value.get("timezone"))
    }

    /// The configured procedures declared by a company document,
    /// sorted by entry key.
    pub fn company_procedures(&self) -> Result<Vec<super::DeclaredCompanyProcedure>, ConfigError> {
        let company = self
            .value
            .get("company")
            .and_then(Value::as_str)
            .and_then(|s| ProjectSlug::parse(s).ok());
        super::_company::procedures(self.value.get("procedures"), company.as_ref())
    }

    /// Optional jailed-runtime configuration declared by a company document.
    pub fn jailed_runtime(&self) -> Result<Option<super::JailedRuntimeConfig>, ConfigError> {
        super::_jailed::parse_jailed_runtime(self.value.get(super::JAILED_RUNTIME_KEY))
    }

    /// Help-desk lifecycle configuration declared by a company document
    /// (returns shipped defaults when omitted).
    pub fn helpdesk(&self) -> Result<super::HelpdeskConfig, ConfigError> {
        super::_helpdesk::parse_helpdesk(self.value.get(super::HELPDESK_KEY))
    }

    /// Shared-mailbox inbound email responders declared by a company document,
    /// sorted by responder key.
    pub fn email_responders(&self) -> Result<Vec<super::EmailResponderConfig>, ConfigError> {
        let company = self
            .value
            .get("company")
            .and_then(Value::as_str)
            .and_then(|s| ProjectSlug::parse(s).ok());
        super::_email_responder::parse_email_responders(
            self.value.get(super::EMAIL_RESPONDERS_KEY),
            company.as_ref(),
        )
    }

    pub fn webhooks(&self) -> Result<super::WebhookSources, ConfigError> {
        super::_webhooks::parse(self.value.get("webhooks"))
    }

    pub fn ingress(&self) -> Result<super::Ingress, ConfigError> {
        super::_webhooks::ingress(self.value.get("ingress"))
    }

    /// What this computer's configuration shares with the others' about the
    /// ingress; `None` when it names no ingress computer.
    pub fn agreed_ingress(&self) -> Option<super::AgreedIngress> {
        super::_webhooks::agreed(self.value.get("ingress"))
    }

    /// The global inbound conversation routes declared under
    /// `ingress.conversations`, keyed by opaque route token.
    pub fn conversation_routes(
        &self,
    ) -> Result<std::collections::BTreeMap<String, super::ConversationRoute>, ConfigError> {
        super::_conversation_routes::parse(&self.value)
    }

    /// Whether this computer only receives external facts: it is the ingress
    /// and another computer reacts to them, so its events need no runtime.
    /// Reading this computer's ID creates none.
    pub fn receives_only(&self, home: &Home) -> bool {
        let this = crate::machine::existing_machine_id(home).ok().flatten();
        super::_validate::receiving_only(&self.value, this.as_ref())
    }

    /// The computer that reacts to external facts: the one
    /// `ingress.reactions` names, else the ingress; `None` when no ingress is
    /// named.
    pub fn reacting_computer(&self) -> Option<crate::machine::MachineId> {
        let ingress = self.value.get("ingress")?;
        ingress.get("computer")?;
        super::_webhooks::reacting(Some(ingress))
    }

    pub(super) fn nats_raw(&self) -> Option<&Value> {
        self.value.get(super::NATS_KEY)
    }

    /// The value at dotted `path` as a string, interpolated in `env`; a
    /// mapping or list is refused.
    pub fn get_str(&self, path: &str, env: &Env) -> Result<String, ConfigError> {
        match self.get(Some(path), env)? {
            Value::String(text) => Ok(text),
            Value::Bool(b) => Ok(b.to_string()),
            Value::Number(n) => Ok(n.to_string()),
            _ => Err(ConfigError::NotScalar {
                path: path.to_owned(),
            }),
        }
    }

    /// Expands the references of a template read from this configuration
    /// (an action or a notification command) in `env`.
    pub fn expand(&self, template: &str, env: &Env) -> Result<String, ConfigError> {
        Interpolator::new(&self.value, Mode::Expand(env)).expand_text(template, None)
    }

    /// The runtime `runner.runtime` names; the sole compiled runtime when it
    /// is unset. Installed tools and caller context never select one.
    pub fn runner_runtime(&self) -> Result<&'static RuntimeDeclaration, ConfigError> {
        resolve_runtime(self.str_at(&["runner", "runtime"])?)
    }

    /// Whether the global layer explicitly configures `runner.runtime`.
    ///
    /// Distinct from [`Self::runner_runtime`], which falls back to the sole
    /// compiled runtime (`t3`) for CLI caller lookups even on plain non-runner
    /// CLI machines.
    pub fn runner_runtime_configured(&self) -> Result<bool, ConfigError> {
        Ok(self.str_at(&["runner", "runtime"])?.is_some())
    }

    /// Whether event transport and standing procedure activation are active on
    /// this machine: whenever `runner.runtime` is explicitly configured in the
    /// global layer, or this machine is a dedicated receive-only ingress host.
    pub fn events_active(&self, home: &Home) -> Result<bool, ConfigError> {
        Ok(self.runner_runtime_configured()? || self.receives_only(home))
    }

    pub fn caller(&self, env: &Env) -> Result<Option<crate::ids::SessionRef>, ConfigError> {
        Ok(self.runner_runtime()?.caller(env))
    }

    pub fn caller_identity(
        &self,
        env: &Env,
    ) -> Result<Option<crate::interfaces::CallerIdentity>, ConfigError> {
        Ok(env.caller_identity(self.runner_runtime()?.name()))
    }

    /// Whether `features` are available on the chosen runtime; `None` when
    /// they are.
    pub fn unavailable(&self, features: &[Feature]) -> Result<Option<Unavailable>, ConfigError> {
        Ok(_features::availability(self.runner_runtime()?, features))
    }

    /// Whether `module` is switched on (`history` is global-only and defaults
    /// on; `todos` is project-only, defaulting on when a project layer
    /// participates and off outside one).
    pub fn module_enabled(&self, module: Module) -> Result<bool, ConfigError> {
        Ok(self
            .bool_at(&["modules", module.key()])?
            .unwrap_or(module == Module::History))
    }

    /// The project slug of the project layer, if one takes part.
    pub fn project(&self) -> Result<Option<ProjectSlug>, ConfigError> {
        self.str_at(&["project"])?
            .map(|raw| {
                if raw == crate::ids::RELEASE_OWNER {
                    return Err(invalid(
                        "project",
                        &format!(
                            "`{}` is reserved for release-carried platform documentation",
                            crate::ids::RELEASE_OWNER
                        ),
                    ));
                }
                ProjectSlug::parse(raw).map_err(|err| invalid("project", &err.to_string()))
            })
            .transpose()
    }

    /// `agents.<name>.git_author`, when configured.
    pub fn agent_git_author(&self, agent: &str) -> Result<Option<&str>, ConfigError> {
        self.str_at(&["agents", agent, "git_author"])
    }

    /// The machine-local role/profile configuration: the admitted
    /// generation's when this configuration belongs to one.
    pub fn agents(&self) -> Result<super::Agents, ConfigError> {
        match &self.agents {
            Some(agents) => Ok((**agents).clone()),
            None => super::Agents::load(&self.home),
        }
    }

    pub(super) fn secret(&self, reference: &str) -> Result<String, ConfigError> {
        super::resolve_secret(&self.home, reference)
    }

    pub fn github_apps(
        &self,
    ) -> Result<std::collections::BTreeMap<String, crate::github::App>, ConfigError> {
        let Some(value) = self.at(&["github", "apps"]) else {
            return Ok(Default::default());
        };
        crate::github::inventory(value).map_err(|e| invalid("github.apps", &e.to_string()))
    }
    pub fn github_project_app(&self) -> Result<Option<&str>, ConfigError> {
        self.str_at(&["github", "project_app"])
    }

    /// `github.org`: the GitHub organisation that owns the company
    /// repositories this computer creates; `None` when it is not declared.
    pub fn github_org(&self) -> Result<Option<&str>, ConfigError> {
        self.str_at(&["github", "org"])
    }

    /// `github.api_url` (default `https://api.github.com`).
    pub fn github_api_url(&self) -> Result<&str, ConfigError> {
        Ok(self
            .str_at(&["github", "api_url"])?
            .unwrap_or(DEFAULT_GITHUB_API_URL))
    }

    /// Machine-wide release channel (`channel`: `stable` or `edge`, defaulting
    /// to `stable` when omitted).
    pub fn release_channel(&self) -> Result<super::ReleaseChannel, ConfigError> {
        match self.str_at(&[super::CHANNEL_KEY])? {
            None => Ok(super::ReleaseChannel::default()),
            Some(raw) => super::ReleaseChannel::parse(raw)
                .ok_or_else(|| invalid(super::CHANNEL_KEY, "expected `stable` or `edge`")),
        }
    }

    /// `github.repository` (`owner/repo`), when the project sets it; the
    /// default is derived from the remote the default branch tracks.
    pub fn github_repository(&self) -> Result<Option<&str>, ConfigError> {
        self.str_at(&["github", "repository"])
    }

    /// `github.approvers`: the logins whose inbound approvals the work
    /// record accepts (empty by default).
    pub fn github_approvers(&self) -> Result<Vec<&str>, ConfigError> {
        let Some(list) = self.at(&["github", "approvers"]) else {
            return Ok(Vec::new());
        };
        list.as_sequence()
            .ok_or_else(|| invalid("github.approvers", "is not a list"))?
            .iter()
            .map(|item| {
                item.as_str()
                    .ok_or_else(|| invalid("github.approvers", "holds a non-string login"))
            })
            .collect()
    }

    /// `workflow.domain` (default `sdlc`).
    pub fn workflow_domain(&self) -> Result<DomainName, ConfigError> {
        let raw = self.str_at(&["workflow", "domain"])?.unwrap_or("sdlc");
        DomainName::parse(raw).map_err(|err| invalid("workflow.domain", &err.to_string()))
    }

    /// Whether the project layer explicitly declares `workflow.domain`.
    pub fn workflow_domain_configured(&self) -> bool {
        self.project_value
            .as_ref()
            .and_then(|v| v.get("workflow"))
            .and_then(|w| w.get("domain"))
            .is_some_and(|d| !d.is_null())
    }

    /// Whether this installation is a bootstrapped company guest VM
    /// (`installation.guest`, global-only default `false`), which excludes
    /// `publish: host` domains during publication and release installation.
    pub fn installation_guest(&self) -> Result<bool, ConfigError> {
        match self.at(&["installation", "guest"]) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(on)) => Ok(*on),
            Some(_) => Err(invalid("installation.guest", "is not a boolean")),
        }
    }

    /// Whether todos classified as irreversible require a human sign-off
    /// (`workflow.irreversible_sign_off`, global default `false`, optional
    /// project override).
    pub fn workflow_irreversible_sign_off(&self) -> Result<bool, ConfigError> {
        match self.at(&["workflow", "irreversible_sign_off"]) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(on)) => Ok(*on),
            Some(_) => Err(invalid(
                "workflow.irreversible_sign_off",
                "is not a boolean",
            )),
        }
    }

    /// `events.watch` (empty by default).
    pub fn events_watch(&self) -> Result<Vec<WatchedRef>, ConfigError> {
        let Some(list) = self.at(&["events", "watch"]) else {
            return Ok(Vec::new());
        };
        if !list.is_sequence() {
            return Err(invalid("events.watch", "is not a list"));
        }
        serde_yaml_ng::from_value(list.clone())
            .map_err(|_| invalid("events.watch", "holds an invalid watched-ref entry"))
    }

    /// Whether the project opted in to automatic review (`review.automatic`).
    pub fn review_automatic(&self) -> Result<bool, ConfigError> {
        match self.at(&["review", "automatic"]) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(on)) => Ok(*on),
            Some(_) => Err(invalid("review.automatic", "is not a boolean")),
        }
    }

    /// Whether every reviewed pull request requires an owner's approval
    /// (`review.owner_approval`, `layered-configuration`, "Owner-review setting").
    pub fn review_owner_approval(&self) -> Result<bool, ConfigError> {
        match self.at(&["review", "owner_approval"]) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(on)) => Ok(*on),
            Some(_) => Err(invalid("review.owner_approval", "is not a boolean")),
        }
    }

    /// Whether the project opted in to contributor pull-request intake
    /// (`review.contributor_intake`, `contributor-pull-requests`, "Activation").
    pub fn review_contributor_intake(&self) -> Result<bool, ConfigError> {
        match self.at(&["review", "contributor_intake"]) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(on)) => Ok(*on),
            Some(_) => Err(invalid("review.contributor_intake", "is not a boolean")),
        }
    }

    /// The locations the project declares regenerable (`regenerable`);
    /// none when it declares nothing.
    pub fn regenerable(&self) -> Result<Vec<RegenerablePath>, ConfigError> {
        match self.at(&[REGENERABLE_KEY]) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(value) => super::_regenerable::parse(value).ok_or_else(|| {
                invalid(
                    REGENERABLE_KEY,
                    "holds an entry that names no location inside the checkout",
                )
            }),
        }
    }

    /// Project-selected remote branch prefixes for dependency CI observation.
    pub fn dependency_branch_prefixes(&self) -> Result<Vec<String>, ConfigError> {
        let Some(value) = self.at(&["ci", "dependency_branch_prefixes"]) else {
            return Ok(vec![
                super::_schema::DEFAULT_DEPENDENCY_BRANCH_PREFIX.to_owned(),
            ]);
        };
        value
            .as_sequence()
            .ok_or_else(|| invalid("ci.dependency_branch_prefixes", "is not a list"))?
            .iter()
            .map(|v| {
                v.as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        invalid("ci.dependency_branch_prefixes", "requires nonempty strings")
                    })
            })
            .collect()
    }

    /// Effective `runner.autostart` configuration: master kill-switch plus
    /// separate `prep` and `work` phase controls.
    pub fn runner_autostart(&self) -> Result<super::AutostartConfig, ConfigError> {
        super::_autostart::from_effective(self.at(&["runner", "autostart"]))
    }

    /// `runner.notify`.
    pub fn runner_notify(&self) -> Result<Notify, ConfigError> {
        parse_notify(self.at(&["runner", "notify"]))
    }

    /// `runner.sweep` safety-sweep cadence (defaults to [`super::_sweep::DEFAULT_SWEEP`]).
    pub fn runner_sweep(&self) -> Result<std::time::Duration, ConfigError> {
        match self.at(&["runner", "sweep"]) {
            None | Some(Value::Null) => Ok(super::_sweep::DEFAULT_SWEEP),
            Some(value) => super::_sweep::parse_value(value)
                .map_err(|refusal| invalid(super::_sweep::RUNNER_SWEEP_KEY, &refusal.reason())),
        }
    }

    /// `runner.disk_headroom_floor` typed thresholds (defaults to
    /// [`super::DiskHeadroomThresholds::default_thresholds`]).
    pub fn runner_disk_headroom(&self) -> Result<super::DiskHeadroomThresholds, ConfigError> {
        match self.at(&["runner", "disk_headroom_floor"]) {
            None => Ok(super::DiskHeadroomThresholds::default_thresholds()),
            Some(value) => super::_disk_headroom::parse_value(value).map_err(|refusal| {
                invalid(
                    super::_disk_headroom::RUNNER_DISK_HEADROOM_FLOOR_KEY,
                    &refusal.reason(),
                )
            }),
        }
    }

    /// Whether this computer runs todos of the developer's other computers
    /// (`runner.build_computer`, default off).
    pub fn runner_build_computer(&self) -> Result<bool, ConfigError> {
        Ok(self
            .bool_at(&["runner", "build_computer"])?
            .unwrap_or(false))
    }

    /// Optional `runner.max_active_todos` (`None` means no count limit).
    pub fn runner_max_active_todos(&self) -> Result<Option<std::num::NonZeroU32>, ConfigError> {
        match self.at(&["runner", "max_active_todos"]) {
            None => Ok(None),
            Some(value) => super::_active_todos::parse_value(value)
                .map(Some)
                .ok_or_else(|| {
                    invalid(
                        super::RUNNER_MAX_ACTIVE_TODOS_KEY,
                        super::_active_todos::REFUSAL,
                    )
                }),
        }
    }

    /// `blueprint.engine`; `None` selects the shipped adapter.
    pub fn blueprint_engine(&self) -> Result<Option<&str>, ConfigError> {
        self.str_at(&["blueprint", "engine"])
    }

    /// Whether the machine's wake-up is installed (`ticks`, default on).
    pub fn ticks_enabled(&self) -> Result<bool, ConfigError> {
        match self.at(&["ticks"]) {
            None | Some(Value::Null) => Ok(true),
            Some(value) => match serde_yaml_ng::from_value::<_schema::OnOff>(value.clone()) {
                Ok(_schema::OnOff::On) => Ok(true),
                Ok(_schema::OnOff::Off) => Ok(false),
                Err(_) => Err(invalid("ticks", "is not `on` or `off`")),
            },
        }
    }

    /// The cockpit reference. Absent or legacy `false` means automatic
    /// setup is owed; a reference selects the existing board to reconcile.
    pub fn board(&self) -> Result<Option<BoardRef>, ConfigError> {
        match self.at(&["board"]) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(true)) => Err(invalid(
                "board",
                "names no project; set it to the GitHub project `<owner>/<number>`, or `false`",
            )),
            Some(value) => match serde_yaml_ng::from_value::<_schema::BoardWire>(value.clone()) {
                Ok(_schema::BoardWire::Disabled(_)) => Ok(None),
                Ok(_schema::BoardWire::Project(text)) => board_ref(&text)
                    .map(Some)
                    .ok_or_else(|| invalid("board", "is not `<owner>/<number>`")),
                Err(_) => Err(invalid(
                    "board",
                    "is not `false` or a GitHub project `<owner>/<number>`",
                )),
            },
        }
    }

    /// The modules the project's flavor requires (`requires`).
    pub fn requires(&self) -> Result<Vec<Module>, ConfigError> {
        let Some(list) = self.at(&["requires"]) else {
            return Ok(Vec::new());
        };
        if !list.is_sequence() {
            return Err(invalid("requires", "is not a list"));
        }
        serde_yaml_ng::from_value(list.clone())
            .map_err(|_| invalid("requires", "names an unknown module"))
    }

    fn at(&self, path: &[&str]) -> Option<&Value> {
        path.iter()
            .try_fold(&self.value, |value, key| value.get(*key))
    }

    fn str_at(&self, path: &[&str]) -> Result<Option<&str>, ConfigError> {
        match self.at(path) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(invalid(&path.join("."), "is not a string")),
        }
    }

    fn bool_at(&self, path: &[&str]) -> Result<Option<bool>, ConfigError> {
        match self.at(path) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(invalid(&path.join("."), "is not true or false")),
        }
    }
}

/// A GitHub project (Projects v2): its owner's login and its number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardRef {
    pub owner: String,
    pub number: u64,
}

impl BoardRef {
    /// `<owner>/<number>` read as a project reference.
    pub fn parse(text: &str) -> Option<Self> {
        board_ref(text)
    }
}

impl std::fmt::Display for BoardRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.owner, self.number)
    }
}

/// `<owner>/<number>` read as a project reference.
pub(crate) fn board_ref(text: &str) -> Option<BoardRef> {
    let (owner, number) = text.split_once('/')?;
    let owner_ok =
        !owner.is_empty() && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let number: u64 = number.parse().ok().filter(|n| *n > 0)?;
    owner_ok.then(|| BoardRef {
        owner: owner.to_owned(),
        number,
    })
}

fn invalid(key: &str, message: &str) -> ConfigError {
    ConfigError::InvalidValue {
        key: key.to_owned(),
        message: message.to_owned(),
    }
}

/// Defaults, then the global layer, then the project layer — each layer
/// contributing only the keys it may hold.
pub(crate) fn effective_value(
    global: Option<&Value>,
    project: Option<&Value>,
) -> Result<Value, ConfigError> {
    let mut value = _schema::defaults(LayerKind::Global);
    for declaration in runtime_declarations() {
        if declaration.shipped_yaml.trim().is_empty() {
            continue;
        }
        let shipped: Value =
            serde_yaml_ng::from_str(declaration.shipped_yaml).map_err(|source| {
                ConfigError::Parse {
                    path: format!("shipped/{}.yaml", declaration.name).into(),
                    source,
                }
            })?;
        overlay(&mut value, &shipped);
    }
    if let Some(global) = global {
        overlay(&mut value, &_schema::permitted(global, LayerKind::Global));
    }
    if let Some(project) = project {
        overlay(&mut value, &_schema::defaults(LayerKind::Project));
        overlay(&mut value, &_schema::permitted(project, LayerKind::Project));
    } else if let Some(modules) = value.get_mut("modules").and_then(Value::as_mapping_mut) {
        // Outside an adopted project, `modules.todos` is effectively off so
        // unadopted / global-only reads and general docs `@config: modules.todos`
        // resolve cleanly to `false` rather than missing-key errors.
        modules.insert(Value::String("todos".into()), Value::Bool(false));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_project_reads_refuse_an_unknown_schema() {
        assert!(matches!(
            OfflineDefaults::from_project_bytes(Some(b"project: demo\n")),
            Err(ConfigError::UnknownSchema { .. })
        ));
    }

    #[test]
    fn offline_project_reads_refuse_machine_owned_settings() {
        assert!(matches!(
            OfflineDefaults::from_project_bytes(Some(
                format!(
                    "schema_version: {}\nproject: demo\nagents: {{order: [claude]}}\n",
                    crate::config::PROJECT_SCHEMA_VERSION
                )
                .as_bytes()
            )),
            Err(ConfigError::Invalid(_))
        ));
    }

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    fn config(global: &str, project: Option<&str>) -> Configuration {
        crate::config::_runtime::install_fixture();
        let project = project.map(|raw| (PathBuf::from("/unused/project"), yaml(raw)));
        Configuration::from_layers(
            &Home::at_user_home("/unused".into()),
            Some(yaml(global)),
            project,
        )
        .unwrap()
    }

    const GLOBAL: &str = "schema_version: 19\nmodules: {history: false}\n\
        runner: {autostart: {enabled: true}, runtime: t3, notify: 'notify-me'}\n\
        github: {api_url: 'http://github.local'}\n\
        runtimes: [{name: a, session_id_env: A}, {name: b, session_id_env: B, agent: claude}]\n\
        agents: {order: [claude], tier: strong, claude: {git_author: 'C <c@x>'}}\n";

    #[test]
    fn the_project_overrides_where_permitted_and_never_the_machines_keys() {
        let project = "schema_version: 9\nproject: demo\nmodules: {todos: false, history: true}\n\
            runner: {autostart: {work: {bug: false}}, runtime: a}\nruntimes: []\nticks: 'off'\n\
            agents: {order: [other]}\n";
        let cfg = config(GLOBAL, Some(project));
        assert!(!cfg.module_enabled(Module::Todos).unwrap());
        assert!(!cfg.module_enabled(Module::History).unwrap());
        let autostart = cfg.runner_autostart().unwrap();
        assert!(autostart.allows(super::super::AutostartPhase::Work, "change"));
        assert!(!autostart.allows(super::super::AutostartPhase::Work, "bug"));
        assert!(autostart.allows(super::super::AutostartPhase::Prep, "bug"));
        let global = config(GLOBAL, None);
        assert_eq!(
            cfg.runner_runtime().unwrap(),
            global.runner_runtime().unwrap()
        );
        assert_eq!(
            cfg.ticks_enabled().unwrap(),
            global.ticks_enabled().unwrap()
        );
    }

    #[test]
    fn a_malformed_project_container_does_not_hide_the_machines_settings() {
        let global = config(GLOBAL, None);
        for project in [
            "schema_version: 1\nproject: p\nrunner: text\ngithub: ~\nagents: ~\n",
            "schema_version: 1\nproject: p\nrunner: [1]\ngithub: 3\nagents: text\n",
        ] {
            let cfg = config(GLOBAL, Some(project));
            assert_eq!(
                cfg.runner_notify().unwrap(),
                global.runner_notify().unwrap()
            );
            assert_eq!(
                cfg.github_api_url().unwrap(),
                global.github_api_url().unwrap()
            );
            assert_eq!(
                cfg.agent_git_author("claude").unwrap(),
                global.agent_git_author("claude").unwrap()
            );
            assert_eq!(
                cfg.runner_runtime().unwrap(),
                global.runner_runtime().unwrap()
            );
        }
    }

    #[test]
    fn requires_decodes_every_module_by_its_key() {
        let names: Vec<&str> = Module::ALL.iter().map(|m| m.key()).collect();
        let cfg = config(
            "schema_version: 1\n",
            Some(&format!(
                "schema_version: 1\nrequires: [{}]\n",
                names.join(", ")
            )),
        );
        assert_eq!(cfg.requires().unwrap(), Module::ALL);
    }

    #[test]
    fn the_global_layer_alone_reads_no_project_keys() {
        let cfg = config("schema_version: 1\n", None);
        assert!(matches!(
            cfg.get(Some("board"), &Env::default()),
            Err(ConfigError::MissingKey { .. })
        ));
        assert_eq!(cfg.runner_runtime().unwrap().name(), "t3");
    }

    #[test]
    fn every_agent_action_resolves_beneath_a_partial_machine_entry() {
        let env = Env::default();
        let shipped = config("schema_version: 1\nrunner: {runtime: t3}\n", None);
        let machine = config(
            "schema_version: 1\nrunner: {runtime: t3}\n\
             runtimes: {t3: {inspect_thread: Inspect the child natively.}}\n",
            None,
        );
        for (name, _) in super::super::_runtime::ACTIONS {
            let path = format!("runtime.{name}");
            let instruction = shipped.get_str(&path, &env).unwrap();
            assert!(!instruction.trim().is_empty(), "{name}");
            let resolved = machine.get_str(&path, &env).unwrap();
            if name == "inspect_thread" {
                assert_ne!(resolved, instruction, "{name}");
            } else {
                assert_eq!(resolved, instruction, "{name}");
            }
        }
    }

    #[test]
    fn todos_defaults_on_for_an_adopted_project_and_history_defaults_on_globally() {
        let cfg = config(
            &format!("schema_version: {}\n", super::super::GLOBAL_SCHEMA_VERSION),
            Some(&format!(
                "schema_version: {}\nproject: demo\n",
                super::super::PROJECT_SCHEMA_VERSION
            )),
        );
        assert!(cfg.module_enabled(Module::Todos).unwrap());
        assert!(cfg.module_enabled(Module::History).unwrap());
    }

    #[test]
    fn todos_defaults_off_without_a_project_layer() {
        let cfg = config(
            &format!("schema_version: {}\n", super::super::GLOBAL_SCHEMA_VERSION),
            None,
        );
        assert!(!cfg.module_enabled(Module::Todos).unwrap());
    }

    #[test]
    fn unadopted_and_global_only_reads_resolve_modules_todos_to_false() {
        let cfg = config(
            &format!("schema_version: {}\n", super::super::GLOBAL_SCHEMA_VERSION),
            None,
        );
        assert_eq!(
            cfg.get(Some("modules.todos"), &Env::default()).unwrap(),
            Value::Bool(false)
        );
        let offline = OfflineDefaults::from_project_bytes(None).unwrap();
        assert_eq!(
            offline.get(Some("modules.todos"), &Env::default()).unwrap(),
            Value::Bool(false)
        );
    }

    #[test]
    fn global_todos_is_ignored_and_adopted_project_defaults_on() {
        let cfg = config(
            &format!(
                "schema_version: {}\nmodules: {{todos: false}}\n",
                super::super::GLOBAL_SCHEMA_VERSION
            ),
            Some(&format!(
                "schema_version: {}\nproject: demo\n",
                super::super::PROJECT_SCHEMA_VERSION
            )),
        );
        assert!(cfg.module_enabled(Module::Todos).unwrap());
    }

    #[test]
    fn project_history_is_ignored_and_global_history_stands() {
        let cfg = config(
            &format!(
                "schema_version: {}\nmodules: {{history: true}}\n",
                super::super::GLOBAL_SCHEMA_VERSION
            ),
            Some(&format!(
                "schema_version: {}\nproject: demo\nmodules: {{history: false}}\n",
                super::super::PROJECT_SCHEMA_VERSION
            )),
        );
        assert!(cfg.module_enabled(Module::History).unwrap());
    }

    #[test]
    fn explicit_project_todos_false_opts_out_of_the_adopted_project_default() {
        let cfg = config(
            &format!("schema_version: {}\n", super::super::GLOBAL_SCHEMA_VERSION),
            Some(&format!(
                "schema_version: {}\nproject: demo\nmodules: {{todos: false}}\n",
                super::super::PROJECT_SCHEMA_VERSION
            )),
        );
        assert!(!cfg.module_enabled(Module::Todos).unwrap());
    }

    #[test]
    fn runner_runtime_configured_and_events_active_distinguish_fallback_runtime() {
        let home = Home::at_user_home("/unused".into());
        let plain = config(
            &format!("schema_version: {}\n", super::super::GLOBAL_SCHEMA_VERSION),
            None,
        );
        assert_eq!(plain.runner_runtime().unwrap().name(), "t3");
        assert!(!plain.runner_runtime_configured().unwrap());
        assert!(!plain.events_active(&home).unwrap());

        let configured = config(
            &format!(
                "schema_version: {}\nrunner: {{runtime: t3}}\n",
                super::super::GLOBAL_SCHEMA_VERSION
            ),
            None,
        );
        assert!(configured.runner_runtime_configured().unwrap());
        assert!(configured.events_active(&home).unwrap());
    }

    #[test]
    fn workflow_domain_configured_is_false_when_the_project_omits_it() {
        let cfg = config(
            "schema_version: 10\n",
            Some(&format!(
                "schema_version: {}\nproject: demo\n",
                crate::config::PROJECT_SCHEMA_VERSION
            )),
        );
        assert!(!cfg.workflow_domain_configured());
    }

    #[test]
    fn workflow_domain_configured_is_false_without_a_project_layer() {
        let cfg = config("schema_version: 10\n", None);
        assert!(!cfg.workflow_domain_configured());
    }

    #[test]
    fn workflow_domain_configured_is_false_when_project_declares_null() {
        let cfg = config(
            "schema_version: 10\n",
            Some(&format!(
                "schema_version: {}\nproject: demo\nworkflow: {{domain: ~}}\n",
                crate::config::PROJECT_SCHEMA_VERSION
            )),
        );
        assert!(!cfg.workflow_domain_configured());
    }

    #[test]
    fn workflow_domain_configured_is_true_when_project_declares_a_domain() {
        let cfg = config(
            "schema_version: 10\n",
            Some(&format!(
                "schema_version: {}\nproject: demo\nworkflow: {{domain: sdlc}}\n",
                crate::config::PROJECT_SCHEMA_VERSION
            )),
        );
        assert!(cfg.workflow_domain_configured());
    }
    #[test]
    fn review_owner_approval_defaults_off_and_is_independent_of_automatic_and_todos() {
        let g = super::super::GLOBAL_SCHEMA_VERSION;
        let p = super::super::PROJECT_SCHEMA_VERSION;
        let default_cfg = config(
            &format!("schema_version: {g}\n"),
            Some(&format!("schema_version: {p}\nproject: demo\n")),
        );
        assert!(!default_cfg.review_owner_approval().unwrap());

        let independent = config(
            &format!("schema_version: {g}\n"),
            Some(&format!(
                "schema_version: {p}\nproject: demo\nmodules: {{todos: false}}\nreview: {{automatic: false, owner_approval: true}}\n"
            )),
        );
        assert!(independent.review_owner_approval().unwrap());
        assert!(!independent.review_automatic().unwrap());
    }

    #[test]
    fn installation_guest_defaults_false_and_reads_global_setting() {
        let g = super::super::GLOBAL_SCHEMA_VERSION;
        let p = super::super::PROJECT_SCHEMA_VERSION;
        let default_cfg = config(
            &format!("schema_version: {g}\n"),
            Some(&format!("schema_version: {p}\nproject: demo\n")),
        );
        assert!(!default_cfg.installation_guest().unwrap());

        let guest_on = config(
            &format!("schema_version: {g}\ninstallation: {{guest: true}}\n"),
            Some(&format!("schema_version: {p}\nproject: demo\n")),
        );
        assert!(guest_on.installation_guest().unwrap());

        let guest_off = config(
            &format!("schema_version: {g}\ninstallation: {{guest: false}}\n"),
            None,
        );
        assert!(!guest_off.installation_guest().unwrap());
    }

    #[test]
    fn workflow_irreversible_sign_off_defaults_off_and_project_overrides_global() {
        let g = super::super::GLOBAL_SCHEMA_VERSION;
        let p = super::super::PROJECT_SCHEMA_VERSION;
        let default_cfg = config(
            &format!("schema_version: {g}\n"),
            Some(&format!("schema_version: {p}\nproject: demo\n")),
        );
        assert!(!default_cfg.workflow_irreversible_sign_off().unwrap());

        let inherited = config(
            &format!("schema_version: {g}\nworkflow: {{irreversible_sign_off: true}}\n"),
            Some(&format!("schema_version: {p}\nproject: demo\n")),
        );
        assert!(inherited.workflow_irreversible_sign_off().unwrap());

        let project_on = config(
            &format!("schema_version: {g}\nworkflow: {{irreversible_sign_off: false}}\n"),
            Some(&format!(
                "schema_version: {p}\nproject: demo\nworkflow: {{irreversible_sign_off: true}}\n"
            )),
        );
        assert!(project_on.workflow_irreversible_sign_off().unwrap());

        let project_off = config(
            &format!("schema_version: {g}\nworkflow: {{irreversible_sign_off: true}}\n"),
            Some(&format!(
                "schema_version: {p}\nproject: demo\nworkflow: {{irreversible_sign_off: false}}\n"
            )),
        );
        assert!(!project_off.workflow_irreversible_sign_off().unwrap());
    }
}
