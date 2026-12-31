//! Converge only machine infrastructure demanded by adopted projects. Inspection
//! shares the demand model and executes no infrastructure mutation steps.
//! instrukt's services are found by the names this home gives them; nothing
//! records what installation wrote.
mod _backup;
mod _demand;
mod _documents;
mod _environment;
mod _event_status;
pub(crate) mod _launch;
mod _nats;
mod _package;
mod _participants;
mod _proposals;
mod _registrations;
mod _release_docs;
pub(crate) mod _rotation;
mod _services;
mod _stores;
mod _transcription;
mod _tunnel;
mod _upgrade;
use crate::install::{Scheduler, WakeUp};
pub use _demand::CommandDemand;
use _demand::Demand;
pub use _event_status::events_status;
pub use _participants::{
    BackupStep, BackupTargets, MigrationError, MigrationFindings, MigrationParticipant,
    MigrationSources, UnsafePath,
};
pub use _registrations::Registrations;
pub use _upgrade::Upgraded;
use instrukt_blueprint::{Graphify, GraphifyState, graphify_version};
use instrukt_core::{
    config::{Configuration, Env},
    fsx::LockGuard,
    home::Home,
};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum InstallationError {
    #[error("cannot read adopted-project demand: {0}")]
    Demand(String),
    #[error("{resource} inspection failed: {detail}")]
    Inspection {
        resource: &'static str,
        detail: String,
    },
    #[error(transparent)]
    Configuration(#[from] instrukt_core::config::ConfigError),
    #[error(transparent)]
    Filesystem(#[from] instrukt_core::fsx::FsError),
    #[error(transparent)]
    State(#[from] crate::state::StateError),
    #[error("live-home upgrade failed: {0}")]
    Migration(#[source] Box<MigrationError>),
}
impl From<MigrationError> for InstallationError {
    fn from(error: MigrationError) -> Self {
        Self::Migration(Box::new(error))
    }
}
fn inspection_error(resource: &'static str, error: impl std::fmt::Display) -> InstallationError {
    InstallationError::Inspection {
        resource,
        detail: error.to_string(),
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum ResourceKind {
    #[serde(rename = "wake-up")]
    WakeUp,
    #[serde(rename = "backup timer")]
    BackupTimer,
    #[serde(rename = "receiver")]
    Receiver,
    #[serde(rename = "nats")]
    Nats,
    #[serde(rename = "speech-to-text")]
    Transcription,
    #[serde(rename = "graphify")]
    Graphify,
    #[serde(rename = "runner service")]
    Runner,
    #[serde(rename = "runtime project")]
    RuntimeProject,
    #[serde(rename = "platform docs")]
    PlatformDocs,
    #[serde(rename = "outbound tunnel")]
    Tunnel,
}
impl ResourceKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::WakeUp => "wake-up",
            Self::BackupTimer => "backup timer",
            Self::Receiver => "receiver",
            Self::Nats => "nats",
            Self::Transcription => "speech-to-text",
            Self::Graphify => "graphify",
            Self::Runner => "runner service",
            Self::RuntimeProject => "runtime project",
            Self::PlatformDocs => "platform docs",
            Self::Tunnel => "outbound tunnel",
        }
    }
}
impl std::fmt::Display for ResourceKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Installed,
    Reused,
    Repaired,
    Withdrawn,
    ExternallySupplied,
    Unmet,
}
impl std::fmt::Display for Disposition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Installed => "installed",
            Self::Reused => "reused",
            Self::Repaired => "repaired",
            Self::Withdrawn => "withdrawn",
            Self::ExternallySupplied => "externally_supplied",
            Self::Unmet => "unmet",
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickMode {
    NoDemand,
    Operator,
    Launchd,
    Systemd,
    Cron,
    MissingOrBroken,
}
impl std::fmt::Display for TickMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoDemand => "no_demand",
            Self::Operator => "operator",
            Self::Launchd => "launchd",
            Self::Systemd => "systemd",
            Self::Cron => "cron",
            Self::MissingOrBroken => "missing_or_broken",
        })
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct Resource {
    pub name: ResourceKind,
    pub disposition: Disposition,
    pub paths: Vec<PathBuf>,
    pub projects: Vec<String>,
    pub detail: String,
}
/// The runner service's state (`module-installation`, "Runner service").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    /// The service is loaded and its process is alive; it may be waiting
    /// for the runner lock.
    Running,
    /// There is demand, and its service is missing, stale, stopped,
    /// unloaded or cannot be inspected.
    Unmet,
    /// An owned service remains and there is no demand.
    Obsolete,
    /// There is no demand and no owned service.
    NoDemand,
}

/// The runner service as an installation or inspection found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ServiceStatus {
    pub state: ServiceState,
    /// Why it is unmet or obsolete, or a prerequisite it still lacks while
    /// it runs, such as starting at boot on Linux.
    pub cause: Option<String>,
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub resources: Vec<Resource>,
    pub findings: Vec<String>,
    pub notices: Vec<String>,
    /// The runner service, when this convergence considered it.
    #[serde(skip)]
    pub runner_service: Option<ServiceStatus>,
    /// Secret-free outbound tunnel diagnostic status populated during
    /// read-only convergence (`instrukt events status`).
    #[serde(skip)]
    pub(super) tunnel_status: Option<serde_json::Value>,
}
impl Report {
    pub fn healthy(&self) -> bool {
        self.findings.is_empty()
    }
    fn finding(&mut self, name: impl std::fmt::Display, error: impl std::fmt::Display) {
        tracing::warn!(event="installation_unmet",resource=%name,error=%error);
        self.findings.push(format!("{name}: {error}"));
    }
    fn resource(
        &mut self,
        name: ResourceKind,
        disposition: Disposition,
        paths: Vec<PathBuf>,
        projects: &[String],
        detail: impl Into<String>,
    ) {
        tracing::info!(
            event = "installation_resource",
            resource = %name,
            disposition = %disposition
        );
        self.resources.push(Resource {
            name,
            disposition,
            paths,
            projects: projects.to_vec(),
            detail: detail.into(),
        });
    }
}
/// Which slice of demanded infrastructure `instrukt install` converges or
/// inspects (`project/instrukt/spec/feature/runner/module-installation`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InstallScope {
    /// Converge every demanded resource and withdraw obsolete owned units.
    #[default]
    All,
    /// Limit convergence to todos (including implicit blueprint `graphifyy`).
    Todos,
    /// Limit convergence to event transport, readers, and receiver.
    Events,
    /// Limit convergence to history wake-up and merged-search messaging.
    History,
    /// Limit convergence to conversations' dependencies: the runner service.
    Conversations,
}

#[derive(Clone)]
pub struct Request<'a> {
    pub home: &'a Home,
    pub cwd: &'a std::path::Path,
    pub env: &'a Env,
    pub runtimes: &'a crate::runtime::RuntimeRegistry,
    pub scheduler: Scheduler,
    pub wake: WakeUp<'a>,
    pub check: bool,
    pub scope: InstallScope,
    pub github: &'a dyn crate::interfaces::GitHubReadiness,
    pub now: jiff::Timestamp,
    /// The company hosted here, whose conversations section the report
    /// shows; none shows none.
    pub company: Option<&'a dyn crate::interfaces::CompanyPorts>,
    /// Cloneable declarations inspected against the home of this invocation.
    pub migrations: MigrationSources,
    /// Whether the upgrade boundary migrated this home before convergence:
    /// a registered runner service then restarts onto it, whichever module
    /// the install names.
    pub migrated: bool,
    /// Invoked from `instrukt run --service` during in-service self-update:
    /// converge units without stopping the active runner service (which exits
    /// cleanly afterward so the service manager restarts onto the new binary).
    pub defer_runner_restart: bool,
    /// Host-made outside-call meter for installation downloads (such as `nats-server`).
    pub meter: &'a instrukt_outside::CallMeter,
    /// Release-carried platform documentation port wired by the CLI binary.
    pub release_docs: Option<&'a dyn instrukt_core::interfaces::ReleaseDocs>,
    /// What the computer's service managers report registered, shared by
    /// everything this request looks up.
    pub registrations: Registrations,
}

/// Upgrade and convergence acquire independent locks. Rebuild the request
/// after entering writing so it uses the current home and clock.
pub fn install<C, E>(
    context: &mut C,
    check: bool,
    defer_runner_restart: bool,
    upgrade_home: impl FnOnce(&C) -> Result<Upgraded, E>,
    enter_writing: impl FnOnce(&mut C) -> Result<(), E>,
    apply: impl FnOnce(
        &C,
        &dyn Fn(&Request<'_>) -> Result<Report, InstallationError>,
    ) -> Result<Report, E>,
) -> Result<Report, E> {
    let upgraded = if check {
        Upgraded::default()
    } else {
        let upgraded = upgrade_home(context)?;
        enter_writing(context)?;
        upgraded
    };
    let mut report = apply(context, &|request| {
        let mut report = converge(&Request {
            check,
            migrated: upgraded.migrated,
            defer_runner_restart,
            ..request.clone()
        })?;
        if !check
            && !defer_runner_restart
            && report.healthy()
            && let Some(snapshot) = upgraded.rotation_snapshot.as_ref()
        {
            _rotation::retire_after_direct_install(request, snapshot, &mut report.notices);
        }
        Ok(report)
    })?;
    report.notices.splice(0..0, upgraded.notices);
    Ok(report)
}

/// The upgrade boundary of an existing home: backs up, then migrates,
/// everything an earlier release left behind
/// (`project/instrukt/spec/feature/runner/module-installation`). Runs before
/// convergence; a registered runner service restarts only afterwards.
pub fn upgrade(request: &Request<'_>) -> Result<Upgraded, InstallationError> {
    let _lock = LockGuard::acquire(
        &request.home.locks_dir().join("installation.lock"),
        std::time::Duration::from_secs(30),
    )?;
    Ok(request
        .migrations
        .migrate(request.home, request.company, request.now)?)
}
/// A failed resource leaves completed resources recorded, so a rerun repairs
/// observed drift rather than trusting the previous overall outcome.
pub fn converge(request: &Request<'_>) -> Result<Report, InstallationError> {
    let _lock = if request.check {
        None
    } else {
        Some(LockGuard::acquire(
            &request.home.locks_dir().join("installation.lock"),
            std::time::Duration::from_secs(30),
        )?)
    };
    let mut report = Report::default();
    if request.scheduler == Scheduler::Launchd
        && request.wake.locations.launch_agents
            != request
                .home
                .machine_user_home()
                .join("Library/LaunchAgents")
    {
        report.notices.push("alternate LaunchAgents directory is loaded explicitly; it is not automatically scanned at login".into());
    }
    let demand = _demand::read(request.home, request.cwd, &mut report, request.company)
        .map_err(|e| InstallationError::Demand(e.to_string()))?;
    if request.check && matches!(request.scope, InstallScope::All | InstallScope::Todos) {
        for work in &demand.work {
            if let Err(error) =
                request
                    .github
                    .reflection_ready(&work.repository, work.board.as_ref(), request.now)
            {
                let detail = match &error {
                    instrukt_core::github::AppError::RateLimited { until: Some(until) } => {
                        format!("{error}; retry at {until}")
                    }
                    _ => error.to_string(),
                };
                report.finding(
                    format!("project {} GitHub reflection", work.project),
                    detail,
                );
            }
        }
    }
    let global = Configuration::load_global(request.home)?;
    if request.check {
        request
            .migrations
            .inspect(request.home, request.company, false)?
            .findings(&mut report);
    }
    if matches!(request.scope, InstallScope::All | InstallScope::Todos) {
        graphify(request, &demand.blueprint, &mut report);
    }
    if !request.check {
        // An earlier release's record of what installation wrote: the names
        // this home gives its services replace it.
        match instrukt_core::fsx::remove_file(
            request.home.state_dir().join("installation/owned.json"),
        ) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => report.finding("installation record", error),
        }
    }
    if request.scope == InstallScope::All
        && let Err(error) = _services::withdraw_legacy(request, demand.complete, &mut report)
    {
        report.finding("earlier registrations", error);
    }
    // Before admission is judged: installation may write the `nats` entry
    // that event responses and company connectors need, and on macOS the local
    // speech-to-text server's `llm.transcription` entry before the runner
    // service restarts. Converge release platform docs afterward so their
    // cached global-input digest reflects the final global `instrukt.yaml`
    // and the next `instrukt install` takes the fast `reused` path.
    _nats::converge(request, &demand, &mut report);
    _transcription::converge(request, &demand, &mut report);
    if request.scope == InstallScope::All {
        _release_docs::converge(request, &mut report);
        admission_findings(request, &mut report);
        _backup::converge(request, &mut report);
    }
    let runner_in_scope = match request.scope {
        InstallScope::All => true,
        InstallScope::Conversations => {
            !demand.conversations.is_empty()
                || !demand.conversation_blockers.is_empty()
                || !demand.unreadable_homes.is_empty()
                || _services::registered(request, ResourceKind::Runner)
        }
        InstallScope::Todos => {
            !demand.watched_todos.is_empty()
                || !demand.shared_todos.is_empty()
                || _services::registered(request, ResourceKind::Runner)
        }
        InstallScope::History | InstallScope::Events => false,
    };
    if runner_in_scope || (request.migrated && _services::registered(request, ResourceKind::Runner))
    {
        runner_service(request, &demand, &mut report);
    }
    runtime_projects(request, &demand, &mut report);
    if request.scope == InstallScope::Conversations {
        fleet_permissions(request, &demand, &mut report);
        boot_prerequisite(request, &demand, &mut report);
        return Ok(report);
    }
    if request.scope == InstallScope::All
        || (request.scope == InstallScope::History
            && (!demand.history.is_empty() || demand.projects().is_empty()))
        || (request.scope == InstallScope::Events
            && (!demand.events.is_empty() || demand.projects().is_empty()))
        || (request.scope == InstallScope::Todos
            && (!demand.todos.is_empty() || demand.projects().is_empty()))
    {
        let required = !demand.projects().is_empty() && global.ticks_enabled()?;
        let projects = demand.projects();
        let tick = _services::tick(request);
        if let Err(error) = _services::reconcile(
            request,
            &tick,
            required,
            demand.complete,
            &projects,
            &mut report,
        ) {
            report.finding("wake-up", error);
        }
        if !projects.is_empty() && !global.ticks_enabled()? {
            report.resource(
                ResourceKind::WakeUp,
                Disposition::ExternallySupplied,
                vec![],
                &projects,
                "ticks off: operator supplies scheduling",
            );
        }
    }
    if !matches!(request.scope, InstallScope::Todos | InstallScope::History) {
        if let Err(error) = receiver(request, &demand, &mut report) {
            report.finding("receiver", error);
        }
        _tunnel::converge(request, demand.complete, &mut report);
    }
    fleet_permissions(request, &demand, &mut report);
    if request.scope == InstallScope::All
        && let Err(error) = _services::report_unknown(request, &mut report)
    {
        report.finding("registrations", error);
    }
    boot_prerequisite(request, &demand, &mut report);
    Ok(report)
}

/// The runtime projects of the execution roots the selected modules start
/// sessions in (`module-installation`, "Runtime projects of execution
/// roots"), under one rule for company homes and project checkouts alike:
/// a missing one is created, or reported under `--check`; none is ever
/// withdrawn. With no root selected, the runtime is not asked.
fn runtime_projects(request: &Request<'_>, demand: &Demand, report: &mut Report) {
    use crate::runtime::ExecutionRootMode;
    use _demand::RuntimeProjectModule;
    let selected = |module: RuntimeProjectModule| match request.scope {
        InstallScope::All => true,
        InstallScope::Todos => module == RuntimeProjectModule::Todos,
        InstallScope::Events => module == RuntimeProjectModule::Events,
        InstallScope::Conversations => module == RuntimeProjectModule::Conversations,
        InstallScope::History => false,
    };
    // One row per canonical root, naming every home that demands it.
    let mut roots: Vec<(PathBuf, PathBuf, Vec<String>)> = Vec::new();
    for entry in demand
        .runtime_projects
        .iter()
        .filter(|entry| selected(entry.module))
    {
        let canonical = entry
            .checkout
            .canonicalize()
            .unwrap_or_else(|_| entry.checkout.clone());
        match roots.iter_mut().find(|(_, root, _)| *root == canonical) {
            Some((_, _, labels)) => {
                if !labels.contains(&entry.label) {
                    labels.push(entry.label.clone());
                }
            }
            None => roots.push((entry.checkout.clone(), canonical, vec![entry.label.clone()])),
        }
    }
    if roots.is_empty() {
        return;
    }
    let adapter = match Configuration::load_global(request.home)
        .and_then(|global| global.runner_runtime())
        .map_err(|error| error.to_string())
        .and_then(|runtime| {
            request
                .runtimes
                .adapter(runtime.name(), request.env)
                .map_err(|error| error.to_string())
        }) {
        Ok(adapter) => adapter,
        Err(error) => {
            for (root, _, labels) in &roots {
                report.resource(
                    ResourceKind::RuntimeProject,
                    Disposition::Unmet,
                    vec![root.clone()],
                    labels,
                    error.to_string(),
                );
                report.finding(format!("runtime project {}", root.display()), &error);
            }
            return;
        }
    };
    let mode = if request.check {
        ExecutionRootMode::Check
    } else {
        ExecutionRootMode::Ensure
    };
    let platform_dir = request.home.platform_dir();
    let prepared: Vec<Result<(), String>> = roots
        .iter()
        .map(|(root, _, _)| {
            if *root == platform_dir {
                crate::standing::prepare_platform_dir(request.home, request.check)
            } else {
                Ok(())
            }
        })
        .collect();
    let asked: Vec<&std::path::Path> = roots
        .iter()
        .zip(&prepared)
        .filter(|(_, prepared)| prepared.is_ok())
        .map(|((root, _, _), _)| root.as_path())
        .collect();
    let answers = adapter.execution_roots(&asked, mode);
    let mut answers = answers.into_iter();
    for ((root, _, labels), prepared) in roots.iter().zip(prepared) {
        let name = format!("runtime project {}", root.display());
        let answer = match prepared {
            Ok(()) => answers.next(),
            Err(cause) => {
                report.finding(&name, &cause);
                report.resource(
                    ResourceKind::RuntimeProject,
                    Disposition::Unmet,
                    vec![root.clone()],
                    labels,
                    cause,
                );
                None
            }
        };
        let Some(answer) = answer else {
            continue;
        };
        let (disposition, detail) = match answer {
            Ok(status) => match status.project_id {
                Some(project) if status.created => (
                    Disposition::Installed,
                    format!("created runtime project {project}"),
                ),
                Some(project) => (Disposition::Reused, format!("runtime project {project}")),
                None => {
                    let cause =
                        "no runtime project is rooted here; run `instrukt install`".to_owned();
                    report.finding(&name, &cause);
                    (Disposition::Unmet, cause)
                }
            },
            Err(error) => {
                let cause = error.to_string();
                report.finding(&name, &cause);
                (Disposition::Unmet, cause)
            }
        };
        report.resource(
            ResourceKind::RuntimeProject,
            disposition,
            vec![root.clone()],
            labels,
            detail,
        );
    }
}

/// The admission findings that withhold a responsibility on this computer
/// though the rest of the layer is admitted: automatic review switched on
/// without what it needs (`review.automatic`), `TodosNeedScreening`, a
/// declaration of regenerable output that is not admitted (which withholds
/// worktree reclamation for its project), and thread retention or global home
/// backup withholding (`backup` is reported directly by [`_backup::converge`]).
/// `EventsNeedTransport` is excluded here so `install --check` does not
/// duplicate `_nats::converge` (while `events status --json` continues
/// reporting `admission.findings`). On a check, the two identities' readiness
/// is asked for every project admitted for automatic review.
fn admission_findings(request: &Request<'_>, report: &mut Report) {
    use instrukt_core::config::FindingKind;
    let Ok(candidate) = instrukt_core::config::Admitted::load(request.home) else {
        return;
    };
    match instrukt_core::todo_lists::left_behind(request.home) {
        Ok(left) => {
            for (project, todos) in left {
                report.notices.push(format!(
                    "project {project}: its todos are kept on your home computer, and open ones from before are only here: {}; create anew what you still want",
                    todos.join(", ")
                ));
            }
        }
        // An older or damaged database is a finding of its own.
        Err(error) => tracing::debug!(event = "todo_lists_unread", %error),
    }
    // Reclamation is reported withheld for the projects admission withheld
    // it for, with the findings that did.
    let withheld: Vec<std::path::PathBuf> = candidate
        .generation
        .projects()
        .iter()
        .filter(|project| !project.reclamation)
        .map(|project| {
            project
                .checkout
                .join(instrukt_core::config::CONFIG_FILE_NAME)
        })
        .collect();
    for finding in &candidate.findings {
        let label = format!("{} `{}`", finding.document.display(), finding.key);
        if matches!(
            finding.kind,
            FindingKind::ConnectorsNeedTransport
                | FindingKind::AutomaticReviewNotReady
                | FindingKind::TodosNeedScreening
        ) {
            report.finding(label, &finding.message);
        } else if instrukt_core::config::withholds_thread_retention(finding) {
            report.finding(
                label,
                format!(
                    "{}; thread retention is withheld on this computer while the runner's other work runs",
                    finding.message
                ),
            );
        } else if instrukt_core::config::withholds_reclamation(finding)
            && withheld.contains(&finding.document)
        {
            report.finding(
                label,
                format!(
                    "{}; reclaiming the declared output of this project's idle worktrees is withheld on this computer, and a delivered todo's worktree is still released",
                    finding.message
                ),
            );
        }
    }
    // The proposal pull-request credential is checked where it enters, on
    // install and on its check alike, for every company home admitted for
    // automatic review.
    _proposals::readiness(request, &candidate, report);
    if !request.check {
        return;
    }
    for project in candidate
        .generation
        .projects()
        .iter()
        .filter(|project| project.review)
        .filter(|project| {
            !instrukt_core::todo_lists::left_to_keeper(request.home, &project.config, &project.slug)
                .unwrap_or(false)
        })
    {
        let repository: Result<String, String> = project
            .config
            .github_api_url()
            .map_err(|error| error.to_string())
            .and_then(|api_url| {
                instrukt_core::github::repository(&project.config, api_url, &project.checkout)
                    .map_err(|error| error.to_string())
            });
        let label = format!(
            "{} `{}`",
            project
                .checkout
                .join(instrukt_core::config::CONFIG_FILE_NAME)
                .display(),
            instrukt_core::config::REVIEW_AUTOMATIC_KEY
        );
        let repository = match repository {
            Ok(repository) => repository,
            Err(error) => {
                report.finding(label, error);
                continue;
            }
        };
        use instrukt_core::interfaces::ReviewReadiness;
        match request.github.review_readiness(&repository, request.now) {
            ReviewReadiness::Met { .. } => {}
            ReviewReadiness::Unmet(message) => report.finding(label, message),
            ReviewReadiness::CannotAsk(cause) => report.finding(
                label,
                format!("GitHub cannot be asked whether automatic review's identities are ready on {repository}: {cause}"),
            ),
        }
    }
}

/// On Linux every owned unit is a systemd user unit that has to run without
/// a login; one finding names those that need the user's service manager to
/// start at boot when it does not. A wake-up or daily backup timer registered
/// with cron needs no such setting, and instrukt never changes it.
fn boot_prerequisite(request: &Request<'_>, demand: &_demand::Demand, report: &mut Report) {
    if request.scheduler != Scheduler::SystemdUser {
        return;
    }
    let units: Vec<&str> = [
        (ResourceKind::Runner, "the runner service"),
        (ResourceKind::Receiver, "the receiver's socket and service"),
        (ResourceKind::Nats, "the local NATS server"),
        (ResourceKind::Tunnel, "the outbound tunnel service"),
        (ResourceKind::WakeUp, "the minute timer"),
        (ResourceKind::BackupTimer, "the daily home backup timer"),
    ]
    .into_iter()
    .filter(|(kind, _)| {
        (*kind == ResourceKind::Runner && !demand.runner_service().is_empty())
            || (*kind == ResourceKind::Tunnel && _tunnel::designated_here(request.home))
            || _services::registered(request, *kind)
    })
    .map(|(_, unit)| unit)
    .collect();
    if units.is_empty() {
        return;
    }
    if let Err(cause) = lingering() {
        report.finding(
            "user service manager",
            format!("{cause}; it is needed by {}", units.join(", ")),
        );
    }
}
/// Where `nats` is written and this run covers a demand for messaging
/// ([`Demand::messaging`]), the cluster endpoint must serve the computer
/// fleet's query for this computer's key
/// (`project/instrukt/spec/feature/runner/module-installation`).
fn fleet_permissions(request: &Request<'_>, demand: &Demand, report: &mut Report) {
    // Read again: installation may have just written `nats`.
    let global = &match Configuration::load_global(request.home) {
        Ok(global) => global,
        Err(error) => return report.finding("fleet NATS", error),
    };
    let demanded = || -> anyhow::Result<bool> {
        Ok(global.nats_declaration()?.is_some() && demand.messaging(request, global)?)
    };
    match demanded() {
        Ok(false) => {}
        Ok(true) => {
            let prepared = match crate::computer_fleet::open(global) {
                Ok(fleet) => fleet.prepare(request.check).map_err(|error| {
                    anyhow::anyhow!(
                        "{error}; let this computer's key provision and use the fleet query's stream and membership bucket on the cluster NATS endpoint, then run `instrukt install`"
                    )
                }),
                Err(crate::computer_fleet::Unopened::Unusable(error)) => Err(error.into()),
                Err(crate::computer_fleet::Unopened::NotConfigured) => Ok(()),
            };
            if let Err(error) = prepared {
                report.finding("fleet NATS", error);
            }
        }
        Err(error) => report.finding("fleet NATS", error),
    }
}

/// The owned service that keeps `instrukt run` running while a company home
/// declares a connector or todos demand it on this computer (shared across
/// computers or running on a configured runtime); withdrawn when that demand
/// ends. Its state is recorded in the report as it was found.
fn runner_service(request: &Request<'_>, demand: &Demand, report: &mut Report) {
    let desired = _services::runner(request);
    let demanded = demand.runner_service();
    let paths = desired.files.keys().cloned().collect::<Vec<_>>();
    let status = |state, cause: Option<String>| ServiceStatus {
        state,
        cause,
        paths: paths.clone(),
    };
    let found = if !demand.conversation_blockers.is_empty() {
        let cause = demand.conversation_blockers.join("; ");
        report.finding(ResourceKind::Runner, &cause);
        status(ServiceState::Unmet, Some(cause))
    } else if demanded.is_empty() && !demand.unreadable_homes.is_empty() {
        // An unreadable home may declare a connector: the demand is
        // unresolved and nothing is withdrawn on the strength of it.
        let cause = demand.unreadable_homes.join("; ");
        report.finding(ResourceKind::Runner, &cause);
        status(ServiceState::Unmet, Some(cause))
    } else if demanded.is_empty() {
        if !_services::registered(request, ResourceKind::Runner) {
            status(ServiceState::NoDemand, None)
        } else {
            let check = request.check;
            match _services::withdraw_named(request, ResourceKind::Runner, demand.complete, report)
            {
                Ok(()) if check => status(
                    ServiceState::Obsolete,
                    Some("no company home declares a connector and no todos demand the runner service".into()),
                ),
                Ok(()) => status(ServiceState::NoDemand, None),
                Err(error) => {
                    let cause = error.to_string();
                    report.finding(ResourceKind::Runner, &cause);
                    status(ServiceState::Obsolete, Some(cause))
                }
            }
        }
    } else if request.scheduler == Scheduler::Crontab {
        report.resource(
            ResourceKind::Runner,
            Disposition::Unmet,
            vec![],
            &demanded,
            "no service manager keeps a process running",
        );
        let cause = "conversations and todos on a runtime need a service manager that keeps `instrukt run` running: launchd on macOS or a systemd user manager on Linux; cron cannot keep a process running";
        report.finding(ResourceKind::Runner, cause);
        status(ServiceState::Unmet, Some(cause.into()))
    } else {
        // The boot prerequisite is a cause of the service's status beside
        // whatever its process shows.
        // The boot prerequisite is reported once for every owned unit; here
        // it is only a cause of the service's status.
        let boot = if request.scheduler == Scheduler::SystemdUser {
            lingering().err()
        } else {
            None
        };
        let (state, cause) = match _services::runner_service(
            request,
            &desired,
            demand.complete,
            &demanded,
            report,
        ) {
            Ok(None) => (ServiceState::Running, None),
            Ok(Some(cause)) => (ServiceState::Unmet, Some(cause)),
            Err(error) => {
                let cause = error.to_string();
                report.finding(ResourceKind::Runner, &cause);
                (ServiceState::Unmet, Some(cause))
            }
        };
        let cause = match (cause, boot) {
            (Some(cause), Some(boot)) => Some(format!("{cause}; {boot}")),
            (cause, boot) => cause.or(boot),
        };
        status(state, cause)
    };
    report.runner_service = Some(found);
}

/// Whether the user's systemd manager starts at boot without a login, read
/// from the user's linger state; instrukt never changes it.
fn lingering() -> Result<(), String> {
    let uid = rustix::process::getuid().as_raw().to_string();
    let door = "the user's systemd manager does not start at boot without a login, so instrukt's owned units wait for one; enable it with `loginctl enable-linger`";
    match crate::process::Invocation::program(
        "loginctl",
        &["show-user", &uid, "--property=Linger", "--value"],
    )
    .run(std::time::Duration::from_secs(10))
    {
        Ok(result) if result.success && result.stdout.trim() == "yes" => Ok(()),
        Ok(result) if result.success => Err(door.into()),
        Ok(_) | Err(_) => Err(format!(
            "cannot read the user's linger state with loginctl; {door}"
        )),
    }
}
fn graphify(request: &Request<'_>, projects: &[String], report: &mut Report) {
    if projects.is_empty() {
        return;
    }
    let tool = match Graphify::new(request.home) {
        Ok(tool) => tool,
        Err(error) => {
            report.finding("Graphify", error);
            return;
        }
    };
    let state = tool.inspect();
    let disposition = match state {
        GraphifyState::Ready => Disposition::Reused,
        other if request.check => {
            report.finding(
                "Graphify",
                format!(
                    "expected graphify {}: {other}; run `instrukt install`",
                    graphify_version()
                ),
            );
            Disposition::Unmet
        }
        other => match tool.install() {
            Ok(()) if other == GraphifyState::Missing => Disposition::Installed,
            Ok(()) => Disposition::Repaired,
            Err(error) => {
                report.finding("Graphify", error);
                Disposition::Unmet
            }
        },
    };
    report.resource(
        ResourceKind::Graphify,
        disposition,
        vec![tool.binary()],
        projects,
        format!("release pin {}", graphify_version()),
    );
}

/// Reads the recorded machine identity without minting one on a read-only path.
fn require_recorded_machine_id(home: &Home) -> anyhow::Result<instrukt_core::machine::MachineId> {
    instrukt_core::machine::existing_machine_id(home)
        .map_err(|_| {
            anyhow::anyhow!(
                "invalid or unreadable machine identity; restore the recorded machine-id before receiver placement or withdrawal"
            )
        })?
        .ok_or_else(|| {
            anyhow::anyhow!(
                "machine identity missing/unreadable; restore the recorded machine-id before receiver placement or withdrawal"
            )
        })
}

fn receiver(request: &Request<'_>, demand: &Demand, report: &mut Report) -> anyhow::Result<()> {
    let global = Configuration::load_global(request.home)?;
    let mut projects = Vec::new();
    let mut ingress_port = None;
    let mut health_probe = None;
    for record in &demand.sources {
        let config = &record.config;
        // Ingress is a machine setting: a company document carries none.
        let ingress = global.ingress()?;
        if require_recorded_machine_id(request.home)? != ingress.computer {
            continue;
        }
        let sources = config.webhooks()?;
        let webhook_home = match record.kind {
            "company" => instrukt_core::config::WebhookHome::Company(record.slug.clone()),
            _ => instrukt_core::config::WebhookHome::Project(record.slug.clone()),
        };
        for (domain, source) in &sources {
            health_probe = Some(_launch::ReceiverProbe::SignedWebhook {
                route: format!("/hooks/inbound/{}/{}/{domain}", record.kind, record.slug),
            });
            let protocol = source
                .protocol()
                .map_err(|e| anyhow::anyhow!("{} source {domain}: {e}", record.label()))?;
            if protocol == instrukt_core::config::WebhookProtocol::Bearer
                && !ingress
                    .url
                    .as_deref()
                    .is_some_and(instrukt_core::config::https_ingress_url_admitted)
            {
                anyhow::bail!(
                    "{} source {domain}: bearer webhooks require an https ingress.url",
                    record.label()
                );
            }
            let resolved = source
                .resolve(request.home, &record.secrets)
                .map_err(|e| anyhow::anyhow!("{} source {domain}: {e}", record.label()))?;
            if protocol == instrukt_core::config::WebhookProtocol::Bearer
                && instrukt_core::config::bearer_secret_conflicts(
                    request.home,
                    Some(&webhook_home),
                    domain,
                    &resolved,
                    Some((&sources, &record.secrets)),
                )
            {
                anyhow::bail!(
                    "{} source {domain}: bearer token is shared with another webhook source; configure a dedicated secret",
                    record.label()
                );
            }
        }
        projects.push(match record.kind {
            "project" => record.slug.to_string(),
            kind => format!("{kind}:{}", record.slug),
        });
        ingress_port = Some(ingress.port);
    }
    if ingress_port.is_none()
        && global.events_active(request.home)?
        && global.ingress_url()?.is_some()
        && let Ok(ingress) = global.ingress()
        && require_recorded_machine_id(request.home)? == ingress.computer
    {
        ingress_port = Some(ingress.port);
        health_probe = Some(_launch::ReceiverProbe::SignInReturn);
        projects.push("ingress:url".into());
    }
    if let instrukt_core::config::FeedbackAdmission::Admitted(cfg) =
        instrukt_core::config::inspect_global_feedback_receiver(request.home)?
    {
        let ingress = global.ingress()?;
        if require_recorded_machine_id(request.home)? == ingress.computer {
            if ingress_port.is_none() {
                ingress_port = Some(cfg.port());
                health_probe = Some(_launch::ReceiverProbe::Feedback);
            }
            projects.push("feedback:receiver".into());
        }
    }
    if let Some(port) = ingress_port {
        let ingress = global.ingress()?;
        anyhow::ensure!(
            ingress.port == port,
            "projects disagree with machine ingress; align ingress.computer and port before install"
        );
        anyhow::ensure!(
            request.scheduler != Scheduler::Crontab,
            "receiver requires launchd or systemd user socket custody; cron supplies ticks only"
        );
        let probe =
            health_probe.ok_or_else(|| anyhow::anyhow!("receiver has no valid health route"))?;
        let receiver = _services::receiver_definition(request, port, probe.clone())?;
        _services::reconcile(request, &receiver, true, demand.complete, &projects, report)?;
        if !request.check {
            _launch::receiver_health(port, &probe)?;
        }
    } else {
        _services::withdraw_named(request, ResourceKind::Receiver, demand.complete, report)?;
    }
    Ok(())
}
#[derive(Serialize)]
pub struct TickStatus {
    pub mode: TickMode,
    pub registration: Report,
    pub last_wakeup: Option<jiff::Timestamp>,
    pub stale: bool,
}
pub fn ticks_status(
    request: &Request<'_>,
    now: jiff::Timestamp,
) -> Result<TickStatus, InstallationError> {
    let mut demand_report = Report::default();
    let demand = _demand::read(
        request.home,
        request.cwd,
        &mut demand_report,
        request.company,
    )
    .map_err(|e| InstallationError::Demand(e.to_string()))?;
    ticks_status_with_demand(request, &demand, now)
}

fn ticks_status_with_demand(
    request: &Request<'_>,
    demand: &Demand,
    now: jiff::Timestamp,
) -> Result<TickStatus, InstallationError> {
    let mut registration = Report::default();
    let enabled = !demand.projects().is_empty();
    let policy = Configuration::load_global(request.home)?.ticks_enabled()?;
    let inspection = Request {
        check: true,
        scope: InstallScope::All,
        ..request.clone()
    };
    let tick = _services::tick(&inspection);
    if enabled && policy {
        _services::reconcile(
            &inspection,
            &tick,
            true,
            demand.complete,
            &demand.projects(),
            &mut registration,
        )
        .map_err(|e| inspection_error("wake-up", e))?;
    }
    let last = crate::ticks::last_wakeup(&crate::state::RunnerState::new(request.home))?;
    let stale = enabled && crate::ticks::status(last, now).stale;
    Ok(TickStatus {
        mode: if !enabled {
            TickMode::NoDemand
        } else if !policy {
            TickMode::Operator
        } else if registration.healthy() {
            match request.scheduler {
                Scheduler::Launchd => TickMode::Launchd,
                Scheduler::SystemdUser => TickMode::Systemd,
                Scheduler::Crontab => TickMode::Cron,
            }
        } else {
            TickMode::MissingOrBroken
        },
        registration,
        last_wakeup: last,
        stale,
    })
}
/// Inspect retained failure identities and coordinates without exposing payloads.
pub fn dead_letters(request: &Request<'_>) -> Result<Vec<serde_json::Value>, InstallationError> {
    Configuration::load_global(request.home)
        .map_err(anyhow::Error::from)
        .and_then(|config| crate::consumers::dead_letters(&config))
        .map_err(|e| inspection_error("dead letters", e))
}
