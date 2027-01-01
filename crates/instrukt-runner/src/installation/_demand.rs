use super::Report;
use crate::runner::{self, RunnerError};
use instrukt_core::config::Admitted;
use instrukt_core::{config::Feature, publication::PublishedRecord};
use instrukt_core::{
    config::{Configuration, Module},
    home::Home,
};
use std::path::Path;
/// Command admission shares installation's demand sources, without inspecting
/// resources or updating project registrations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandDemand {
    Run,
    Tick,
    Sessions,
}

impl CommandDemand {
    pub fn require(
        self,
        home: &Home,
        root: Option<&Path>,
        conversations: impl FnOnce(&Admitted) -> bool,
    ) -> Result<Configuration, RunnerError> {
        let config = Configuration::load(home, root)?;
        let admitted = Admitted::load(home)
            .map_err(|error| match self {
                Self::Sessions => RunnerError::from(error),
                // Both wake commands read history first. Keep its failure context.
                _ => crate::history::HistoryError::Source(error.to_string()).into(),
            })?
            .generation;
        if (self != Self::Sessions
            && (admitted.history_enabled()?
                || admitted.thread_retention().is_some()
                || matches!(
                    instrukt_core::config::inspect_global_feedback_curation(home)?,
                    instrukt_core::config::FeedbackAdmission::Admitted(_)
                )))
            || (self != Self::Tick && conversations(&admitted))
            || config.module_enabled(Module::Todos)?
            || Configuration::load_global(home)?.runner_runtime_configured()?
            || !runner::considered(&admitted).is_empty()
        {
            return Ok(config);
        }
        Err(RunnerError::NoDemand(match self {
            Self::Run => {
                "`instrukt run` serves runner events (`runner.runtime`), the todos and history modules, configured retention and conversations, and none is enabled; configure `runner.runtime` globally, enable `modules.todos` in a project or `modules.history` globally, configure `runner.purge_finished_after`, or declare a connector in a company home"
            }
            Self::Sessions => {
                "`instrukt sessions` serves runner events (`runner.runtime`), the todos module and the sessions conversations start, and none is enabled; configure `runner.runtime` globally, enable `modules.todos` in a project, or declare a connector in a company home"
            }
            Self::Tick => {
                "`instrukt tick` serves runner events (`runner.runtime`), the todos and history modules and configured retention, and none is enabled; configure `runner.runtime` globally, enable `modules.todos` in a project or `modules.history` globally, or configure `runner.purge_finished_after`"
            }
        }))
    }
}

/// One home declaring a nonempty source map: a project or a company home.
pub(super) struct SourceDemand {
    /// The home's kind as its source paths name it: `project` or `company`.
    pub kind: &'static str,
    pub slug: instrukt_core::ids::ProjectSlug,
    /// The configuration holding the home's `webhooks:` declarations.
    pub config: Configuration,
    /// The protected file its signing references resolve from.
    pub secrets: instrukt_core::config::SecretSource,
}
impl SourceDemand {
    /// The home as demand and findings name it.
    pub fn label(&self) -> String {
        format!("{} {}", self.kind, self.slug)
    }
}
/// The module whose dependency set holds an execution root's runtime
/// project (`module-installation`, "Runtime projects of execution roots").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuntimeProjectModule {
    Conversations,
    Events,
    Todos,
}
/// One execution root whose sessions need the runtime's project rooted
/// exactly there.
pub(super) struct RuntimeProjectDemand {
    pub checkout: std::path::PathBuf,
    /// The home as demand and findings name it.
    pub label: String,
    pub module: RuntimeProjectModule,
}
pub(super) struct WorkDemand {
    pub project: instrukt_core::ids::ProjectSlug,
    pub repository: String,
    pub board: Option<instrukt_core::config::BoardRef>,
}
pub(super) struct Demand {
    pub work: Vec<WorkDemand>,
    pub todos: Vec<String>,
    pub blueprint: Vec<String>,
    pub events: Vec<String>,
    pub history: Vec<String>,
    /// History demand that also serves merged search: operator scope only.
    pub history_search: Vec<String>,
    pub sources: Vec<SourceDemand>,
    /// Company homes declaring a connector while conversations are on, as
    /// `company:<name>`: they demand the runner service.
    pub conversations: Vec<String>,
    /// That this computer shares todos with the developer's others, which a
    /// running runner answers: it demands the runner service.
    pub shared_todos: Vec<String>,
    /// That this computer runs todos on a configured runtime and therefore
    /// needs `instrukt run` to keep the standing host-pressure watch connected.
    pub watched_todos: Vec<String>,
    /// Company homes declaring an MCP server with sign-in, as
    /// `company:<name>`: they demand messaging.
    pub sign_in: Vec<String>,
    /// Why declared conversation demand cannot be served: a connector's
    /// company whose runtime cannot carry conversations.
    pub conversation_blockers: Vec<String>,
    /// Company homes that cannot be read, each with its cause: they leave
    /// the demand unresolved, since each may declare a connector.
    pub unreadable_homes: Vec<String>,
    pub complete: bool,
    pub runtime_projects: Vec<RuntimeProjectDemand>,
}
impl Demand {
    /// What demands the runner service.
    pub fn runner_service(&self) -> Vec<String> {
        [
            self.conversations.as_slice(),
            &self.shared_todos,
            &self.watched_todos,
        ]
        .concat()
    }

    /// Whether `request` covers a demand for the messaging endpoints:
    /// operator history, which serves merged search; events (the ingress's
    /// included, which publishes whether or not a source is declared) or a
    /// sign-in server; and, once `nats` is written, the todos or events
    /// wake-up or the runner service, whose runner keeps this computer in the
    /// computer fleet. Company history and a wake-up that serves only history
    /// maintenance demand none
    /// (`project/instrukt/spec/feature/runner/module-installation`, Local NATS server).
    pub fn messaging(
        &self,
        request: &super::Request<'_>,
        global: &Configuration,
    ) -> anyhow::Result<bool> {
        self.messaging_for(request.home, request.scope, global)
    }

    fn messaging_for(
        &self,
        home: &Home,
        scope: super::InstallScope,
        global: &Configuration,
    ) -> anyhow::Result<bool> {
        let history = !self.history_search.is_empty();
        let events = !self.events.is_empty()
            || !self.sign_in.is_empty()
            || (global.events_active(home)? && global.ingress_url()?.is_some());
        let written = global.nats_declaration()?.is_some();
        let dispatching = !self.todos.is_empty() || !self.events.is_empty();
        let wake_up = written && dispatching && global.ticks_enabled()?;
        let service = !self.runner_service().is_empty();
        Ok(match scope {
            super::InstallScope::All => history || events || wake_up || service,
            super::InstallScope::History => history,
            super::InstallScope::Events => events,
            super::InstallScope::Todos => {
                wake_up || !self.watched_todos.is_empty() || !self.shared_todos.is_empty()
            }
            super::InstallScope::Conversations => !self.conversations.is_empty(),
        })
    }

    pub fn projects(&self) -> Vec<String> {
        let mut names = self.todos.clone();
        names.extend(self.events.clone());
        names.extend(self.history.clone());
        names.sort();
        names.dedup();
        names
    }
}
pub(super) fn read(
    home: &Home,
    cwd: &std::path::Path,
    report: &mut Report,
    company: Option<&dyn crate::interfaces::CompanyPorts>,
) -> anyhow::Result<Demand> {
    let mut demand = Demand {
        work: vec![],
        todos: vec![],
        blueprint: vec![],
        events: vec![],
        history: vec![],
        history_search: vec![],
        sources: vec![],
        conversations: vec![],
        shared_todos: vec![],
        watched_todos: vec![],
        sign_in: vec![],
        conversation_blockers: vec![],
        unreadable_homes: vec![],
        complete: true,
        runtime_projects: Vec::new(),
    };
    let scope = match company
        .map(|company| company.history_scope(home))
        .transpose()
    {
        Ok(scope) => scope,
        Err(error) => {
            tracing::warn!(event="history_installation_scope_unavailable",%error);
            None
        }
    };
    let operator = scope == Some(crate::interfaces::HistoryScope::Operator);
    let global = Configuration::load_global(home)?;
    let events = global.events_active(home)?;
    let records = PublishedRecord::load_all(home)?;
    if records.is_empty() && global.module_enabled(Module::History)? {
        let label = match &scope {
            Some(crate::interfaces::HistoryScope::Company(company)) => format!("company:{company}"),
            _ => "machine".into(),
        };
        demand.history.push(label);
    }
    let current = instrukt_core::git::worktree_root(cwd)?;
    let current_project = current
        .as_ref()
        .map(|root| Configuration::load(home, Some(root)))
        .transpose()?
        .and_then(|c| c.project().transpose())
        .transpose()?;
    for record in records {
        let result = (|| -> anyhow::Result<()> {
            let config = if home.opening() == instrukt_core::home::Opening::Diagnostic {
                if current_project.as_ref() == Some(&record.project) {
                    Configuration::load(home, current.as_deref())?
                } else {
                    Configuration::load_recorded_project(home, &record.project, &record.checkout)?
                }
            } else {
                anyhow::ensure!(
                    record.checkout.join("instrukt.yaml").is_file(),
                    "declaring checkout/configuration unavailable; restore project {} before shared withdrawal",
                    record.project
                );
                Configuration::load(home, Some(&record.checkout))?
            };
            anyhow::ensure!(
                config.project()?.as_ref() == Some(&record.project),
                "registered project identity differs from checkout"
            );
            let todos = config.module_enabled(Module::Todos)?;
            // What only reflecting a list needs is the keeper's to have.
            let keeps_list = instrukt_core::todo_lists::served_here(
                home,
                global.runner_build_computer()?,
                &record.project,
            )?;
            if todos {
                demand.blueprint.push(record.project.to_string());
            }
            if config.module_enabled(Module::History)? {
                demand.history.push(record.project.to_string());
            }
            let repository = if todos {
                demand.todos.push(record.project.to_string());
                if home.opening() == instrukt_core::home::Opening::Diagnostic
                    && current_project.as_ref() != Some(&record.project)
                {
                    // The setting alone, on purpose: an inspection reads no other
                    // project's checkout, and recording keeps the derived
                    // repository as this setting.
                    anyhow::ensure!(
                        config.github_repository()?.is_some(),
                        "missing recorded GitHub repository; run instrukt install"
                    );
                }
                Some(instrukt_core::github::repository(
                    &config,
                    config.github_api_url()?,
                    &record.checkout,
                )?)
            } else {
                None
            };
            if let Some(repository) = repository.as_ref().filter(|_| keeps_list) {
                demand.work.push(WorkDemand {
                    project: record.project.clone(),
                    repository: repository.clone(),
                    board: config.board()?,
                });
            }
            if events {
                demand.events.push(record.project.to_string());
            }
            let runtime_project = |module| RuntimeProjectDemand {
                checkout: record.checkout.clone(),
                label: format!("project {}", record.project),
                module,
            };
            if todos {
                demand
                    .runtime_projects
                    .push(runtime_project(RuntimeProjectModule::Todos));
            }
            if events && !config.receives_only(home) {
                demand
                    .runtime_projects
                    .push(runtime_project(RuntimeProjectModule::Events));
            }
            let sources = config.webhooks()?;

            let features = if todos {
                vec![Feature::TodoDispatch, Feature::RecurringTasks]
            } else if events && !config.receives_only(home) {
                vec![Feature::StandingAgents]
            } else {
                vec![]
            };
            if let Some(unavailable) = config.unavailable(&features)? {
                anyhow::bail!("{}", unavailable.describe(&features));
            }
            if home.opening() != instrukt_core::home::Opening::Diagnostic {
                config.record_project(&record.project, repository.as_deref())?;
            }
            if events && !sources.is_empty() {
                demand.sources.push(SourceDemand {
                    kind: "project",
                    slug: record.project.clone(),
                    config,
                    secrets: instrukt_core::config::SecretSource::Machine,
                });
            }
            Ok(())
        })();
        if let Err(error) = result {
            demand.complete = false;
            report.finding(format!("project {}", record.project), error);
        }
    }
    if operator {
        demand.history_search = demand.history.clone();
    }
    if shares_todos(home, &global, !demand.todos.is_empty())? {
        demand
            .shared_todos
            .push("todos on several computers".into());
    } else if watches_todos(home, &global, !demand.todos.is_empty())? {
        demand.watched_todos.push("todos on this computer".into());
    }
    companies(home, &mut demand, report)?;
    platform(home, &mut demand, report)?;
    Ok(demand)
}

/// Whether this computer runs todos on a configured runtime and needs the
/// owned runner service (`instrukt run`) to keep the standing host-pressure
/// watch connected whether or not another runtime client is subscribed
/// (`project/instrukt/spec/feature/runner/host-resource-admission`,
/// `project/instrukt/spec/feature/runner/module-installation`).
fn watches_todos(home: &Home, global: &Configuration, todos: bool) -> anyhow::Result<bool> {
    Ok(todos
        && global.ticks_enabled()?
        && global.runner_runtime_configured()?
        && !global.receives_only(home))
}

/// Whether this computer shares todos with the developer's others over the
/// cluster endpoint: as a build computer, or as one that hands out its own
/// `todos` (`project/instrukt/spec/feature/runner/build-computers`).
fn shares_todos(home: &Home, global: &Configuration, todos: bool) -> anyhow::Result<bool> {
    let clustered = global
        .nats_declaration()?
        .is_some_and(|declared| declared.cluster_url.is_some());
    let own = matches!(
        instrukt_core::config::home_owner(home),
        Ok(instrukt_core::config::HomeOwner::Operator)
    ) && !global.installation_guest()?;
    let hands_out = todos
        && global.ticks_enabled()?
        && global.events_active(home)?
        && !global.receives_only(home);
    Ok(clustered && own && (global.runner_build_computer()? || hands_out))
}

/// Active event responses (`runner.runtime` configured or receive-only
/// ingress) establish platform-level `events` demand even with zero adopted
/// projects or company homes, and demand `Feature::StandingAgents` plus the
/// machine-local `~/.instrukt/platform/` runtime project unless this computer
/// only receives external facts (`global.receives_only(home)`).
fn platform(home: &Home, demand: &mut Demand, report: &mut Report) -> anyhow::Result<()> {
    let global = Configuration::load_global(home)?;
    if !global.events_active(home)? {
        return Ok(());
    }
    if demand.events.is_empty() {
        demand.events.push("platform".into());
    }
    if !global.receives_only(home) {
        let features = [Feature::StandingAgents];
        if let Some(unavailable) = global.unavailable(&features)? {
            demand.complete = false;
            report.finding("platform", unavailable.describe(&features));
        } else {
            demand.runtime_projects.push(RuntimeProjectDemand {
                checkout: home.platform_dir(),
                label: "platform".into(),
                module: RuntimeProjectModule::Events,
            });
        }
    }
    Ok(())
}

/// Company homes follow the machine's global runner/ingress configuration: a
/// nonempty valid source map demands events infrastructure and the receiver
/// while `events_active` is true (never on a plain non-runner CLI host), and a
/// declared connector demands the runner service. A connector, or active
/// events where this computer runs standing procedures, demands the home's
/// runtime project, with or without sources. A company folder whose document
/// cannot be read or is invalid makes demand incomplete, so shared resources
/// are never withdrawn on its account; where no readable home declares a
/// connector, it keeps the runner service unmet, since it may declare one.
fn companies(home: &Home, demand: &mut Demand, report: &mut Report) -> anyhow::Result<()> {
    let global = Configuration::load_global(home)?;
    let events = global.events_active(home)?;
    for (name, config) in instrukt_core::config::company_homes(home)? {
        let label = format!("company:{name}");
        let mut blocker = None;
        let mut unreadable = None;
        let result = (|| -> anyhow::Result<()> {
            let config = match config {
                Ok(config) => config,
                // A folder without a settings document is no company.
                Err(instrukt_core::config::ConfigError::NoLayer { .. }) => return Ok(()),
                Err(error) => {
                    unreadable = Some(error.to_string());
                    return Err(error.into());
                }
            };
            let runtime_project = |module| RuntimeProjectDemand {
                checkout: home.company_dir(&name),
                label: format!("company {name}"),
                module,
            };
            if config
                .mcp_servers(instrukt_core::config::LayerKind::Company)?
                .values()
                .any(|server| {
                    server.speaker_login == instrukt_core::config::SpeakerLogin::SignIn
                        || server.company_account().is_some()
                })
            {
                demand.sign_in.push(label.clone());
            }
            if !config.connectors()?.is_empty() {
                demand.conversations.push(label.clone());
                let features = [Feature::Conversations];
                if let Some(unavailable) = global.unavailable(&features)? {
                    let cause = unavailable.describe(&features);
                    blocker = Some(cause.clone());
                    anyhow::bail!("{cause}");
                }
                demand
                    .runtime_projects
                    .push(runtime_project(RuntimeProjectModule::Conversations));
            } else if config
                .email_responders()?
                .iter()
                .any(|responder| responder.enabled)
            {
                // Enabled inbound email responders demand the owned runner
                // service even on SMTP-only companies with no chat connectors.
                demand.conversations.push(label.clone());
            }
            if !events {
                return Ok(());
            }
            if !global.receives_only(home) {
                let features = [Feature::StandingAgents];
                if let Some(unavailable) = global.unavailable(&features)? {
                    anyhow::bail!("{}", unavailable.describe(&features));
                }
                demand
                    .runtime_projects
                    .push(runtime_project(RuntimeProjectModule::Events));
            }
            let sources = config.webhooks()?;
            if sources.is_empty() {
                return Ok(());
            }
            demand.events.push(label.clone());
            demand.sources.push(SourceDemand {
                kind: "company",
                slug: name.clone(),
                config,
                secrets: instrukt_core::config::SecretSource::Company(name.clone()),
            });
            Ok(())
        })();
        if let Err(error) = result {
            demand.complete = false;
            report.finding(format!("company {name}"), error);
        }
        if let Some(cause) = blocker {
            demand
                .conversation_blockers
                .push(format!("company {name}: {cause}"));
        }
        if let Some(cause) = unreadable {
            demand
                .unreadable_homes
                .push(format!("company {name} cannot be read: {cause}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
    use instrukt_core::home::Opening;

    fn setup_home(yaml: &str) -> (tempfile::TempDir, Home) {
        crate::history::install_test_runtime();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Diagnostic);
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(home.global_config(), yaml).unwrap();
        (dir, home)
    }

    #[test]
    fn checkout_free_global_events_demands_platform_events_and_runtime_project() {
        let (_dir, home) = setup_home(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\nrunner: {{runtime: t3}}\n"
        ));
        let mut report = Report::default();
        let demand = read(&home, home.root(), &mut report, None).unwrap();
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        assert_eq!(demand.events, vec!["platform"]);
        assert_eq!(demand.runtime_projects.len(), 1);
        assert_eq!(demand.runtime_projects[0].checkout, home.platform_dir());
        assert_eq!(demand.runtime_projects[0].label, "platform");
        assert_eq!(
            demand.runtime_projects[0].module,
            RuntimeProjectModule::Events
        );
    }

    #[test]
    fn receive_only_ingress_excludes_platform_standing_agents_and_runtime_project() {
        let self_id = "0123456789abcdef";
        let other_id = "fedcba9876543210";
        let (_dir, home) = setup_home(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\ningress: {{computer: '{self_id}', reactions: '{other_id}', port: 8787}}\n"
        ));
        std::fs::create_dir_all(home.state_dir()).unwrap();
        std::fs::write(home.machine_id_file(), format!("{self_id}\n")).unwrap();
        let mut report = Report::default();
        let demand = read(&home, home.root(), &mut report, None).unwrap();
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        assert_eq!(demand.events, vec!["platform"]);
        assert!(demand.runtime_projects.is_empty());
    }

    #[test]
    fn core_only_machine_retains_no_demand() {
        let (_dir, home) = setup_home(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\n"
        ));
        let mut report = Report::default();
        let demand = read(&home, home.root(), &mut report, None).unwrap();
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        assert!(demand.projects().is_empty());
        assert!(demand.events.is_empty());
        assert!(demand.runtime_projects.is_empty());
    }
    #[test]
    fn non_runner_cli_host_with_webhooks_demands_no_events_or_sources() {
        let (dir, home) = setup_home(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\n"
        ));
        // Adopted project declaring webhooks and modules.todos: false.
        let repo = dir.path().join("docs-repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(
            repo.join("instrukt.yaml"),
            format!(
                "schema_version: {}\nproject: docs-repo\nmodules: {{todos: false}}\nwebhooks:\n  github:\n    secret: '${{HOOK_SECRET}}'\n",
                instrukt_core::config::PROJECT_SCHEMA_VERSION
            ),
        )
        .unwrap();
        std::fs::create_dir_all(home.publication_state_dir()).unwrap();
        let record = PublishedRecord {
            project: instrukt_core::ids::ProjectSlug::parse("docs-repo").unwrap(),
            checkout: repo.clone(),
            commit: instrukt_core::ids::CommitSha::parse(
                "0123456789abcdef0123456789abcdef01234567",
            )
            .unwrap(),
            remote: None,
        };
        std::fs::write(
            home.publication_state_dir().join("docs-repo.yaml"),
            serde_yaml_ng::to_string(&record).unwrap(),
        )
        .unwrap();
        // Record retained desired project config (read() in Diagnostic mode loads it).
        let cfg = Configuration::load(&home, Some(&repo)).unwrap();
        cfg.record_project(&record.project, None).unwrap();
        // Company home declaring webhooks.
        let company = instrukt_core::ids::ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        std::fs::write(
            company_dir.join(instrukt_core::config::COMPANY_DOCUMENT),
            format!(
                "schema_version: {}\ncompany: acme\nwebhooks:\n  erp:\n    secret: '${{ERP_SECRET}}'\n",
                instrukt_core::config::COMPANY_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let mut report = Report::default();
        let demand = read(&home, &repo, &mut report, None).unwrap();
        assert!(report.findings.is_empty(), "{:?}", report.findings);
        assert!(demand.events.is_empty());
        assert!(demand.sources.is_empty());
        assert!(demand.blueprint.is_empty());
        assert!(demand.todos.is_empty());
        assert!(demand.runtime_projects.is_empty());
    }

    /// Whether a computer with the global settings `settings`, and `company`
    /// as whose it is, keeps the runner service for todos shared with others.
    fn keeps_a_runner(settings: &str, company: Option<&str>, todos: bool) -> bool {
        let (dir, home) = setup_home(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3{settings}\n"
        ));
        if let Some(name) = company {
            std::fs::write(
                dir.path().join("company.yaml"),
                format!("company: {name}\n"),
            )
            .unwrap();
        }
        let global = Configuration::load_global(&home).unwrap();
        shares_todos(&home, &global, todos).unwrap()
    }

    #[test]
    fn a_runner_stays_up_on_the_developers_computers_that_share_todos_and_on_no_companys() {
        let shared = "nats: {seed: '${SEED}', cluster: {url: 'nats://shared.test:4222'}}";
        let build = format!(", build_computer: true}}\n{shared}");
        let home = format!("}}\n{shared}");

        assert!(keeps_a_runner(&build, None, false), "a build computer");
        assert!(keeps_a_runner(&home, None, true), "one with its own todos");
        assert!(!keeps_a_runner(&home, None, false), "one without todos");
        assert!(!keeps_a_runner("}", None, true), "one that shares nothing");
        assert!(!keeps_a_runner(&home, Some("acme"), true), "a company's");
    }

    #[test]
    fn single_computer_todos_with_runtime_demands_runner_service_for_host_pressure_watch() {
        let (_dir, home) = setup_home(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"
        ));
        let global = Configuration::load_global(&home).unwrap();
        assert!(watches_todos(&home, &global, true).unwrap());
        assert!(!watches_todos(&home, &global, false).unwrap());

        let (_dir_cli, home_cli) = setup_home(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\n"
        ));
        let global_cli = Configuration::load_global(&home_cli).unwrap();
        assert!(!watches_todos(&home_cli, &global_cli, true).unwrap());

        let (_dir_off, home_off) = setup_home(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nticks: off\nrunner: {{runtime: t3}}\n"
        ));
        let global_off = Configuration::load_global(&home_off).unwrap();
        assert!(!watches_todos(&home_off, &global_off, true).unwrap());
    }

    fn no_demand() -> Demand {
        Demand {
            work: vec![],
            todos: vec![],
            blueprint: vec![],
            events: vec![],
            history: vec![],
            history_search: vec![],
            sources: vec![],
            conversations: vec![],
            shared_todos: vec![],
            watched_todos: vec![],
            sign_in: vec![],
            conversation_blockers: vec![],
            unreadable_homes: vec![],
            complete: true,
            runtime_projects: vec![],
        }
    }

    #[test]
    fn the_todos_wake_up_alone_keeps_a_written_local_nats() {
        let demand = Demand {
            todos: vec!["demo".into()],
            ..no_demand()
        };
        let demanded = |settings: &str| {
            let (_dir, home) = setup_home(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\n{settings}"
            ));
            let global = Configuration::load_global(&home).unwrap();
            demand
                .messaging_for(&home, super::super::InstallScope::All, &global)
                .unwrap()
        };
        let written =
            "nats: {local: {url: 'nats://127.0.0.1:4222', owned: true}, seed: '${SEED}'}\n";

        assert!(demanded(written));
        assert!(!demanded(""), "one not written yet is not asked for");
        assert!(!demanded(&format!("ticks: off\n{written}")));
    }

    #[test]
    fn a_company_source_alone_demands_the_receiver_on_a_receive_only_ingress() {
        let this = "0123456789abcdef";
        let (_dir, home) = setup_home(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\ningress: {{computer: '{this}', reactions: 'fedcba9876543210', port: 8787}}\n"
        ));
        std::fs::create_dir_all(home.state_dir()).unwrap();
        std::fs::write(home.machine_id_file(), format!("{this}\n")).unwrap();
        let company = instrukt_core::ids::ProjectSlug::parse("acme").unwrap();
        std::fs::create_dir_all(home.company_dir(&company)).unwrap();
        std::fs::write(
            home.company_dir(&company)
                .join(instrukt_core::config::COMPANY_DOCUMENT),
            format!(
                "schema_version: {}\ncompany: acme\nwebhooks:\n  erp:\n    secret: '${{ERP_SECRET}}'\n",
                instrukt_core::config::COMPANY_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let mut report = Report::default();

        let demand = read(&home, home.root(), &mut report, None).unwrap();

        assert!(report.findings.is_empty(), "{:?}", report.findings);
        let sources = demand
            .sources
            .iter()
            .map(|source| (source.kind, &source.slug));
        assert_eq!(sources.collect::<Vec<_>>(), vec![("company", &company)]);
    }

    #[test]
    fn declared_company_connectors_demand_local_nats_even_before_nats_is_written() {
        let (_dir, home) = setup_home(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\n"
        ));
        let global = Configuration::load_global(&home).unwrap();
        let demand = Demand {
            conversations: vec!["company:acme".into()],
            ..no_demand()
        };
        assert!(
            demand
                .messaging_for(&home, super::super::InstallScope::All, &global)
                .unwrap()
        );
        assert!(
            demand
                .messaging_for(&home, super::super::InstallScope::Conversations, &global)
                .unwrap()
        );
        assert!(
            !demand
                .messaging_for(&home, super::super::InstallScope::Todos, &global)
                .unwrap()
        );
    }
}
