//! One command/action catalog shared by admission and role-aware help.
mod _activity;

pub use _activity::{
    classify_error, governed_classification, is_version_refusal, populate_alert_subject,
    resolve_entry_scope,
};

use anyhow::Context as _;
use clap::{ArgMatches, Command};

use instrukt_core::{
    capabilities::{
        Action, Admission, Assignment, BindingHome, BindingRequest, Capabilities, Decision,
        Refusal, Scope, TargetAddress, TodoOperation,
    },
    config::{Agents, Configuration},
    home::Opening,
    ids::{ProjectSlug, SessionRef},
};
use instrukt_runner::standing;
use instrukt_todos::{
    activity::{GovernedAction, OutcomeCode},
    evidence::artifact_names::REVIEW_FINDINGS,
};

use crate::{commands::todo::PhaseArg, context::Ctx, wiring};

#[derive(Debug)]
pub struct PermissionRefused {
    code: OutcomeCode,
    message: String,
}

impl PermissionRefused {
    pub fn new(code: OutcomeCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn code(&self) -> OutcomeCode {
        self.code
    }
}

impl std::fmt::Display for PermissionRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for PermissionRefused {}

/// Classification of a governed CLI invocation for `state/activity.db`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GovernedCommand {
    pub action: GovernedAction,
    pub subject: Option<String>,
    pub human_involved: Option<bool>,
}

/// A recorded assignment with its role's grants.
pub type Recorded = (Assignment, Capabilities);

pub fn caller(ctx: &Ctx) -> anyhow::Result<Option<Recorded>> {
    Ok(caller_identity(ctx)?.1)
}

/// The caller's session as the configured runtime recognizes it, whether or
/// not an assignment is recorded for it, with its recorded assignment and
/// that role's grants.
pub fn caller_identity(ctx: &Ctx) -> anyhow::Result<(Option<SessionRef>, Option<Recorded>)> {
    // Caller resolution reads the machine's configuration converted in
    // memory whatever the command's opening, so a known assignment stays
    // known on a home an earlier release left behind.
    let inspection = ctx.home.opened(instrukt_core::home::Opening::Diagnostic);
    let env = wiring::environment(ctx)?;
    let config = Configuration::load_global(&inspection)?;
    let session = config.caller(&env)?;
    let Some(session) = session else {
        return Ok((None, None));
    };
    let assignment = instrukt_runner::assignments::resolve(
        &ctx.home,
        &session,
        instrukt_todos::work::recorded_assignment,
        instrukt_company::conversations::conversation_assignment,
    )?;
    let recorded = assignment
        .map(|assignment| {
            let agents = Agents::load(&inspection)?;
            let grants = agents.capabilities(assignment.role.as_str())?;
            Ok::<_, anyhow::Error>((assignment, grants))
        })
        .transpose()?;
    Ok((Some(session), recorded))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Governed(GovernedAction),
    Excluded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandDescriptor {
    pub action: Action,
    pub activity: Activity,
    pub opening: Opening,
    pub read_only: bool,
    pub repository_local: bool,
    pub untraced: bool,
    pub strict_inspection: bool,
    pub named_project: bool,
    pub company_init: bool,
}

impl CommandDescriptor {
    const fn write(action: Action, governed: GovernedAction) -> Self {
        Self {
            action,
            activity: Activity::Governed(governed),
            opening: Opening::Write,
            read_only: false,
            repository_local: false,
            untraced: false,
            strict_inspection: false,
            named_project: false,
            company_init: false,
        }
    }

    const fn read(action: Action, governed: GovernedAction) -> Self {
        Self {
            action,
            activity: Activity::Governed(governed),
            opening: Opening::Read,
            read_only: true,
            repository_local: false,
            untraced: false,
            strict_inspection: false,
            named_project: false,
            company_init: false,
        }
    }

    const fn excluded(action: Action, opening: Opening, read_only: bool) -> Self {
        Self {
            action,
            activity: Activity::Excluded,
            opening,
            read_only,
            repository_local: false,
            untraced: false,
            strict_inspection: false,
            named_project: false,
            company_init: false,
        }
    }

    const fn opening(mut self, opening: Opening) -> Self {
        self.opening = opening;
        self
    }

    const fn repository_local(mut self) -> Self {
        self.repository_local = true;
        self
    }

    const fn untraced(mut self) -> Self {
        self.untraced = true;
        self
    }

    const fn strict_inspection(mut self) -> Self {
        self.strict_inspection = true;
        self
    }

    const fn named_project(mut self) -> Self {
        self.named_project = true;
        self
    }

    pub fn governed_action(self) -> Option<GovernedAction> {
        match self.activity {
            Activity::Governed(action) => Some(action),
            Activity::Excluded => None,
        }
    }
}

/// Base command descriptor for every CLI leaf path, used both by invocation
/// resolution and role-aware help (`help` sees only the subcommand tree).
pub fn base_descriptor(path: &[&str]) -> Option<CommandDescriptor> {
    use Action as A;
    use CommandDescriptor as D;
    use GovernedAction as G;
    use Opening::{Boundary, Diagnostic, Quiet, Read, Write};

    Some(match path {
        ["status"] => D::excluded(A::ConfigRead, Diagnostic, true).strict_inspection(),
        ["bugs", "list"] => D::read(A::TodoRead, G::BugsList).named_project(),
        ["bugs", "suppressions"] => D::read(A::TodoRead, G::BugsSuppressions).named_project(),
        ["bugs", "report"] => D::write(A::BugReport, G::BugsReport).named_project(),
        ["bugs", "suppress"] => D::write(A::TodoWrite, G::BugsSuppress),
        ["bugs", "unsuppress"] => D::write(A::TodoWrite, G::BugsUnsuppress),
        ["docs", "index"] => D::read(A::DocsRead, G::DocsIndex).opening(Quiet),
        ["docs", "get"] => D::read(A::DocsRead, G::DocsGet).opening(Quiet),
        ["docs", "schema"] => D::excluded(A::DocsRead, Quiet, true),
        ["docs", "validate"] => D::excluded(A::DocsRead, Quiet, true),
        ["docs", "units"] => D::excluded(A::DocsRead, Quiet, true)
            .repository_local()
            .untraced(),
        ["docs", "budget"] => D::excluded(A::DocsRead, Quiet, true)
            .repository_local()
            .untraced(),
        ["docs", "render"] => D::excluded(A::DocsWrite, Quiet, false)
            .repository_local()
            .untraced(),
        ["docs", "fold"] => D::write(A::DocsWrite, G::DocsFold),
        ["docs", "skills"] => D::write(A::DocsWrite, G::DocsSkills)
            .opening(Read)
            .repository_local()
            .untraced(),
        ["workspace", "list"] => D::read(A::WorkspaceRead, G::WorkspaceList)
            .opening(Quiet)
            .untraced(),
        ["workspace", "show"] => D::read(A::WorkspaceRead, G::WorkspaceShow)
            .opening(Quiet)
            .untraced(),
        ["workspace", "init"] => D::write(A::WorkspaceWrite, G::WorkspaceInit)
            .opening(Quiet)
            .untraced(),
        ["workspace", "update"] => D::write(A::WorkspaceWrite, G::WorkspaceUpdate)
            .opening(Quiet)
            .untraced(),
        ["workspace", "record"] => D::write(A::WorkspaceWrite, G::WorkspaceRecord)
            .opening(Quiet)
            .untraced(),
        ["workspace", "rm"] => D::write(A::WorkspaceWrite, G::WorkspaceRm)
            .opening(Quiet)
            .untraced(),
        ["workspace", "restore"] => D::write(A::WorkspaceWrite, G::WorkspaceRestore)
            .opening(Quiet)
            .untraced(),
        ["todo", "list"] => D::read(A::TodoRead, G::TodoList).named_project(),
        ["todo", "show"] => D::read(A::TodoRead, G::TodoShow),
        ["todo", "create"] => D::write(A::TodoWrite, G::TodoCreate),
        ["todo", "update"] => D::write(A::TodoWrite, G::TodoUpdate),
        ["todo", "freeze"] => D::write(A::TodoWrite, G::TodoFreeze),
        ["todo", "unfreeze"] => D::write(A::TodoWrite, G::TodoUnfreeze),
        ["todo", "remove"] => D::write(A::TodoWrite, G::TodoRemove),
        ["todo", "reactivate"] => D::write(A::TodoWrite, G::TodoReactivate),
        ["todo", "stamp"] => D::write(A::Stamp, G::TodoStamp),
        ["todo", "work"] => D::write(A::TodoOrchestration, G::TodoWork),
        ["todo", "reply"] => D::write(A::TodoOrchestration, G::TodoReply),
        ["todo", "attempt"] => D::write(A::AssignmentWrite, G::TodoAttempt),
        ["todo", "bind"] => D::write(A::AssignmentWrite, G::TodoBind),
        ["todo", "deliver"] => D::write(A::Integration, G::TodoDeliver),
        ["todo", "artifacts", "list"] => D::read(A::ArtifactRead, G::TodoArtifactsList),
        ["todo", "artifacts", "read"] => D::read(A::ArtifactRead, G::TodoArtifactsRead),
        ["todo", "artifacts", "diff"] => D::read(A::ArtifactRead, G::TodoArtifactsDiff),
        ["todo", "artifacts", "write"] => D::write(A::ArtifactWrite, G::TodoArtifactsWrite),
        ["company", "list"] => D::excluded(A::ConfigRead, Quiet, true).untraced(),
        ["company", "reply"] => D::write(A::CompanyReply, G::CompanyReply).opening(Quiet),
        ["company", "status"] => D::write(A::CompanyReply, G::CompanyStatus).opening(Quiet),
        ["company", "administer"] => D::write(A::CompanyReply, G::CompanyAdminister).opening(Quiet),
        ["company", "message"] => D::write(A::CompanyReply, G::CompanyMessage).opening(Quiet),
        ["company", "scheduled", "list"] => {
            D::write(A::CompanyReply, G::CompanyScheduledList).opening(Quiet)
        }
        ["company", "scheduled", "cancel"] => {
            D::write(A::CompanyReply, G::CompanyScheduledCancel).opening(Quiet)
        }
        ["company", "react"] => D::write(A::CompanyReply, G::CompanyReact).opening(Quiet),
        ["company", "members"] => D::write(A::CompanyReply, G::CompanyMembers).opening(Quiet),
        ["company", "channels"] => D::write(A::CompanyReply, G::CompanyChannels).opening(Quiet),
        ["company", "read"] => D::write(A::CompanyReply, G::CompanyRead).opening(Quiet),
        ["company", "customer-channel", "show"] => {
            D::write(A::CompanyReply, G::CompanyCustomerChannelShow).opening(Quiet)
        }
        ["company", "customer-channel", "ensure"] => {
            D::write(A::CompanyReply, G::CompanyCustomerChannelEnsure).opening(Quiet)
        }
        ["company", "customer-channel", "invite"] => {
            D::write(A::CompanyReply, G::CompanyCustomerChannelInvite).opening(Quiet)
        }
        ["company", "customer-channel", "forget"] => {
            D::write(A::CompanyReply, G::CompanyCustomerChannelForget).opening(Quiet)
        }
        ["company", "mail", "show" | "fetch" | "evidence" | "status"] => {
            D::excluded(A::CompanyReply, Quiet, true)
        }
        [
            "company",
            "mail",
            "retry" | "clients" | "sign-in" | "sign-out" | "sync",
        ] => D::excluded(A::CompanyReply, Quiet, false),
        ["sessions", "list"] => D::read(A::SessionObserve, G::SessionsList),
        ["history", "search"] => D::excluded(A::HistoryRead, Quiet, true),
        ["history", "show"] => D::excluded(A::HistoryRead, Quiet, true),
        ["history", "maintain"] => D::excluded(A::HistoryRead, Quiet, false),
        ["history", "extract"] => D::write(A::HistoryRead, G::HistoryExtract).opening(Quiet),
        ["events", "bind"] => D::write(A::StandingBind, G::EventsBind),
        ["events", "alert"] => D::write(A::OperatorAlert, G::EventsAlert),
        ["events", "raise"] => D::write(A::AttentionRaise, G::EventsRaise),
        ["events", "list"] => D::read(A::EventsRead, G::EventsList),
        ["events", "schema"] => D::read(A::EventsRead, G::EventsSchema),
        ["events", "status"] => D::excluded(A::EventsRead, Diagnostic, true).strict_inspection(),
        ["events", "dead-letters"] => D::excluded(A::EventsRead, Quiet, true).strict_inspection(),
        ["jail", "status"] => D::excluded(A::EventsRead, Diagnostic, true).strict_inspection(),
        ["jail", "audit"] => D::excluded(A::EventsRead, Quiet, true).strict_inspection(),
        ["jail", "build-image"] => D::excluded(A::RunnerExecute, Write, false),
        ["jail", "run"] => D::excluded(A::RunnerExecute, Write, false),
        ["helpdesk", "list"] => D::excluded(A::EventsRead, Quiet, true).strict_inspection(),
        ["helpdesk", "reply"] => D::excluded(A::RunnerExecute, Write, false),
        ["helpdesk", "resume"] => D::excluded(A::RunnerExecute, Write, false),
        ["helpdesk", "export"] => D::excluded(A::EventsRead, Quiet, true).strict_inspection(),
        ["helpdesk", "erase"] => D::excluded(A::RunnerExecute, Write, false),
        ["agents", "list"] => D::read(A::AgentsRead, G::AgentsList),
        ["agents", "availability"] => D::read(A::AgentsRead, G::AgentsAvailability),
        ["agents", "select"] => D::read(A::AgentsRead, G::AgentsSelect),
        ["agents", "status"] => D::write(A::AgentsWrite, G::AgentsStatus),
        ["config", "get"] => D::read(A::ConfigRead, G::ConfigGet),
        ["config", "show"] => D::read(A::ConfigRead, G::ConfigShow),
        ["config", "schema"] => D::read(A::ConfigRead, G::ConfigSchema),
        ["config", "validate"] => D::excluded(A::ConfigRead, Diagnostic, true),
        ["config", "init"] => D::write(A::ConfigWrite, G::ConfigInit),
        ["config", "patch"] => D::write(A::ConfigWrite, G::ConfigPatch).opening(Quiet),
        ["secrets", "set"] => D::write(A::SecretsWrite, G::SecretsSet),
        ["secrets", "generate"] => D::write(A::SecretsWrite, G::SecretsGenerate),
        ["hooks", "status"] => D::read(A::RepositoryRead, G::HooksStatus).repository_local(),
        ["hooks", "install"] => D::write(A::RepositoryWrite, G::HooksInstall),
        ["hooks", "remove"] => D::write(A::RepositoryWrite, G::HooksRemove),
        ["hooks", "run"] => D::write(A::CodeCommit, G::HooksRun)
            .opening(Read)
            .repository_local(),
        ["hooks", "worker"] => D::excluded(A::RunnerExecute, Read, false).repository_local(),
        ["init"] => D::write(A::RepositoryWrite, G::Init),
        ["dev-seed"] => D::excluded(A::RepositoryWrite, Write, false),
        ["repo", "commit"] => D::write(A::CodeCommit, G::RepoCommit),
        ["repo", "reclaim"] => D::write(A::CodeCommit, G::RepoReclaim),
        ["repo", "submit"] => D::write(A::CodeCommit, G::RepoSubmit),
        ["sync"] => D::write(A::Publication, G::Sync),
        ["specs", "coverage"] => D::write(A::CodeCheck, G::SpecsCoverage),
        ["specs", "reserve"] => D::read(A::CodeCheck, G::SpecsReserve),
        ["specs", "trace"] => D::read(A::CodeCheck, G::SpecsTrace),
        ["blueprint", "affected"] => D::read(A::CodeCheck, G::BlueprintAffected),
        ["blueprint", "path"] => D::read(A::CodeCheck, G::BlueprintPath),
        ["blueprint", "query"] => D::read(A::CodeCheck, G::BlueprintQuery),
        ["blueprint", "explain"] => D::read(A::CodeCheck, G::BlueprintExplain),
        ["blueprint", "status"] => D::read(A::CodeCheck, G::BlueprintStatus),
        ["blueprint", "worker"] => D::excluded(A::RunnerExecute, Write, false),
        ["eval", "report"] => D::write(A::EvalRead, G::EvalReport),
        ["eval", "query"] => D::read(A::EvalRead, G::EvalQuery),
        ["review", "record"] => D::write(A::Stamp, G::ReviewRecord),
        ["review", "exempt"] => D::write(A::Stamp, G::ReviewExempt),
        ["review", "reply"] => D::write(A::Stamp, G::ReviewReply),
        ["review", "owner-approve"] => D::write(A::Stamp, G::ReviewOwnerApprove),
        ["review", "show"] => D::read(A::ArtifactRead, G::ReviewShow),
        ["review", "read"] => D::read(A::ArtifactRead, G::ReviewRead),
        ["review", "export"] => D::write(A::InstallationWrite, G::ReviewExport),
        ["review", "import"] => D::write(A::InstallationWrite, G::ReviewImport),
        ["review", "outside", "list"] => D::read(A::InstallationWrite, G::ReviewShow),
        ["review", "outside", "show"] => D::read(A::InstallationWrite, G::ReviewShow),
        ["review", "outside", "adopt"] => D::write(A::InstallationWrite, G::ReviewExport),
        ["review", "outside", "decline"] => D::write(A::InstallationWrite, G::ReviewExport),
        ["mcp", "list"] => D::read(A::McpAccess, G::McpList),
        ["mcp", "list-tools"] => D::read(A::McpAccess, G::McpListTools),
        ["mcp", "call"] => D::read(A::McpAccess, G::McpCall),
        ["mcp", "discover"] => D::read(A::McpAccess, G::McpDiscover),
        ["mcp", "check-ingress"] => D::read(A::McpAccess, G::McpCheckIngress),
        ["mcp", "clients"] => D::write(A::McpAccess, G::McpClients),
        ["mcp", "sign-in"] => D::write(A::McpAccess, G::McpSignIn),
        ["mcp", "sign-out"] => D::write(A::McpAccess, G::McpSignOut),
        ["is-safe"] => D::excluded(A::SafetyCheck, Quiet, true),
        ["feedback"] => D::write(A::FeedbackSubmit, G::Feedback),
        ["ticks", "status"] => {
            D::excluded(A::InstallationRead, Diagnostic, true).strict_inspection()
        }
        ["backup", "list"] => D::read(A::InstallationRead, G::BackupList).opening(Quiet),
        ["backup", "run"] => D::write(A::InstallationWrite, G::BackupRun).opening(Quiet),
        ["backup", "restore"] => D::write(A::InstallationWrite, G::BackupRestore).opening(Boundary),
        ["fleet", "members"] => D::excluded(A::InstallationRead, Read, true).strict_inspection(),
        ["fleet", "computers"] => D::excluded(A::InstallationRead, Read, true).strict_inspection(),
        ["fleet", "check-removal"] => {
            D::excluded(A::InstallationRead, Read, true).strict_inspection()
        }
        ["install"] => D::write(A::InstallationWrite, G::Install).opening(Boundary),
        ["install-self"] => D::excluded(A::InstallationWrite, Write, false),
        ["run"] => D::excluded(A::RunnerExecute, Write, false),
        ["tick"] => D::excluded(A::RunnerExecute, Write, false),
        ["webhooks", "serve"] => D::excluded(A::RunnerExecute, Read, true),
        ["ingress", "provision"] => {
            D::write(A::InstallationWrite, G::IngressProvision).opening(Quiet)
        }
        ["ingress", "revoke"] => D::write(A::InstallationWrite, G::IngressRevoke).opening(Quiet),
        _ => return None,
    })
}

pub fn action(path: &[&str]) -> Option<Action> {
    base_descriptor(path).map(|spec| spec.action)
}

/// The command path `matches` selects, and its leaf's matches.
fn command_path(matches: &ArgMatches) -> (Vec<&str>, &ArgMatches) {
    let mut path = Vec::new();
    let mut leaf = matches;
    while let Some((name, sub)) = leaf.subcommand() {
        path.push(name);
        leaf = sub;
    }
    (path, leaf)
}

/// Resolves the command's complete admission, opening, tracing, and activity
/// descriptor once from its leaf path and leaf-dependent flags. Unknown paths
/// fail as catalog defects rather than receiving defaults.
pub fn describe(matches: &ArgMatches) -> anyhow::Result<CommandDescriptor> {
    let (path, leaf) = command_path(matches);
    let mut spec = base_descriptor(&path).ok_or_else(|| {
        anyhow::anyhow!(
            "command `{}` has no action mapping; report this catalog defect",
            path.join(" ")
        )
    })?;
    match path.as_slice() {
        ["install"] if leaf.get_flag("check") => {
            spec.action = Action::InstallationRead;
            spec.activity = Activity::Excluded;
            spec.opening = Opening::Diagnostic;
            spec.read_only = true;
            spec.strict_inspection = true;
        }
        ["docs", "render"] if leaf.get_flag("check") => {
            spec.action = Action::DocsRead;
        }
        ["init"] if leaf.try_get_raw("company").ok().flatten().is_some() => {
            spec.company_init = true;
            spec.opening = Opening::Quiet;
        }
        // A report that is not approved files nothing: it reads, as a listing does.
        ["bugs", "report"] if !leaf.get_flag("approved") => {
            spec.read_only = true;
            spec.opening = Opening::Read;
        }
        // A coverage measurement reads; updating its baseline writes.
        ["specs", "coverage"] if !leaf.get_flag("update_baseline") => {
            spec.read_only = true;
            spec.opening = Opening::Read;
        }
        _ => {}
    }
    Ok(spec)
}

/// Whether the caller's working tree's root document is a project layer,
/// and which project it declares; an unreadable or absent document, or a
/// company's, is no project.
fn root_project(ctx: &Ctx) -> anyhow::Result<Option<instrukt_core::ids::ProjectSlug>> {
    let root = instrukt_core::git::worktree_root(&ctx.cwd)?.unwrap_or_else(|| ctx.cwd.clone());
    let path = root.join(instrukt_core::config::CONFIG_FILE_NAME);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(anyhow::Error::new(error).context(path.display().to_string())),
    };
    Ok(
        match instrukt_core::config::classify_root(bytes.as_deref()) {
            instrukt_core::config::RootDocument::ProjectLayer { slug, .. } => slug,
            _ => None,
        },
    )
}

/// The owning project a work read names with `--project`: the project whose
/// layer it reads, wherever the caller stands.
pub fn named_project(spec: &CommandDescriptor, matches: &ArgMatches) -> Option<ProjectSlug> {
    let (_, leaf) = command_path(matches);
    spec.named_project
        .then(|| leaf.get_one::<ProjectSlug>("project").cloned())
        .flatten()
}

pub fn check(ctx: &Ctx, matches: &ArgMatches) -> anyhow::Result<()> {
    let recorded = caller(ctx)?;
    check_with_caller(ctx, matches, recorded.as_ref())
}

pub fn check_with_caller(
    ctx: &Ctx,
    matches: &ArgMatches,
    recorded: Option<&Recorded>,
) -> anyhow::Result<()> {
    let spec = describe(matches)?;
    let (path, leaf) = command_path(matches);
    let raw = |name: &str| {
        leaf.try_get_raw(name)
            .ok()
            .flatten()
            .and_then(|mut values| values.next())
            .and_then(|v| v.to_str())
    };
    let address = raw("todo").or_else(|| raw("slug"));
    let target = match (path.as_slice(), address) {
        (["init"], _) if spec.company_init => TargetAddress::CompanyInit,
        (["backup", ..], _) => TargetAddress::Backup,
        (["repo", "reclaim"], _) => TargetAddress::Reclaim,
        (["review", ..], _) => TargetAddress::Review,
        (["bugs", "report"], _) => TargetAddress::Report(leaf.get_one("project")),
        (["mcp", ..], _) if leaf.get_flag("operator") => TargetAddress::EnvironmentMcp,
        (["mcp", ..], _) => TargetAddress::Mcp(raw("company")),
        (
            [
                "company",
                "members" | "channels" | "read" | "message" | "react",
            ],
            _,
        )
        | (["company", "scheduled", "list" | "cancel"], _)
        | (["company", "customer-channel", ..], _)
        | (["company", "mail", ..], _) => TargetAddress::CompanyOutreach(leaf.get_one("company")),
        (["events", "bind"], _) => TargetAddress::Bind(BindingRequest {
            procedure: leaf
                .get_one("procedure")
                .context("missing binding procedure")?,
            reservation: raw("reservation"),
            company: leaf.get_one("company"),
        }),
        (["events", "alert"], _) => TargetAddress::Alert {
            feedback_digest: leaf.get_flag("feedback_digest"),
        },
        (["todo", ..], Some(address)) => {
            let operation = match path.as_slice() {
                ["todo", "create"] => TodoOperation::Create,
                ["todo", "stamp"] => TodoOperation::Stamp {
                    build_review: matches!(leaf.get_one("phase"), Some(PhaseArg::BuildReview)),
                    commit: leaf.get_one("commit"),
                },
                ["todo", "artifacts", "write"] => TodoOperation::ArtifactWrite {
                    review_findings: raw("name") == Some(REVIEW_FINDINGS),
                },
                _ => TodoOperation::Existing,
            };
            TargetAddress::Todo(address, operation)
        }
        _ if spec.repository_local => TargetAddress::RepositoryLocal,
        _ => TargetAddress::Checkout,
    };
    check_target(ctx, recorded, spec.action, target, || match target {
        TargetAddress::CompanyInit => "init --company".into(),
        _ => match address {
            Some(name) => format!("{} ({name})", path.join(" ")),
            None => path.join(" "),
        },
    })
}

/// Workspace admission consumes the exact address execution will use.
pub fn check_workspace_with_caller(
    ctx: &Ctx,
    matches: &ArgMatches,
    scope: &instrukt_core::workspace::Scope,
    recorded: Option<&Recorded>,
) -> anyhow::Result<()> {
    let spec = describe(matches)?;
    let (path, _) = command_path(matches);
    check_target(
        ctx,
        recorded,
        spec.action,
        TargetAddress::Workspace(scope),
        || format!("{} ({scope})", path.join(" ")),
    )
}

fn check_target(
    ctx: &Ctx,
    recorded: Option<&Recorded>,
    action: Action,
    target: TargetAddress<'_>,
    label: impl FnOnce() -> String,
) -> anyhow::Result<()> {
    let Some((assignment, grants)) = recorded else {
        return Ok(());
    };
    let admission = Admission {
        home: &ctx.home,
        cwd: &ctx.cwd,
        root_project: &|| root_project(ctx),
        target_identity: &|project, address| {
            Ok(instrukt_todos::work::target_identity(
                &ctx.home,
                project.as_str(),
                address,
            )?)
        },
        binding_home: &|config, request| {
            let home = standing::binding_home(
                &ctx.home,
                config,
                request.procedure,
                request.reservation,
                request.company,
            )?;
            Ok(match home {
                standing::BindingHome::Project(project) => BindingHome::Project(project),
                standing::BindingHome::Platform => BindingHome::Platform,
                standing::BindingHome::Company(company) => BindingHome::Company(company),
            })
        },
    };
    let Decision::Refused {
        reason,
        reclaim_door,
    } = admission.admit(assignment, grants, action, &target)?
    else {
        return Ok(());
    };
    if reason == Refusal::FocusedCuratorAlert {
        return Err(PermissionRefused::new(
            OutcomeCode::RoleScopeRefused,
            instrukt_core::capabilities::FOCUSED_CURATOR_ALERT_REFUSAL,
        )
        .into());
    }
    let code = match reason {
        Refusal::ObjectClaim => OutcomeCode::ObjectClaimRefused,
        Refusal::RoleScope | Refusal::FocusedCuratorAlert => OutcomeCode::RoleScopeRefused,
    };
    let mut refusal = grants.refusal(action, &label());
    if reclaim_door {
        refusal.push_str(&format!(
            "; reclaiming acts on the todo worktree an assignment records, and this session's assignment records none: {}",
            crate::commands::repository::reclaim_door(Some(assignment))
        ));
    }
    Err(PermissionRefused::new(code, refusal).into())
}

pub fn help(mut command: Command, path: &mut Vec<String>, caps: &Capabilities) -> Command {
    let children = command.get_subcommands().cloned().collect::<Vec<_>>();
    for child in children {
        let name = child.get_name().to_owned();
        path.push(name.clone());
        let rendered = help(child, path, caps);
        path.pop();
        command = command.mut_subcommand(name, |_| rendered);
    }
    if let Some(action) = action(&path.iter().map(String::as_str).collect::<Vec<_>>()) {
        let scope = caps.scope(action);
        if !caps.visible(action) {
            command = command
                .hide(true)
                .override_help(caps.refusal(action, &path.join(" ")));
        } else {
            command = command.after_help(format!(
                "Action: {} · scope: {}. Object claims, phase and writer constraints apply.",
                action.name(),
                match scope {
                    Some(Scope::Own) => "own",
                    Some(Scope::Any) => "any",
                    None => "outside usual role surface (awareness only)",
                }
            ));
        }
    } else if !path.is_empty() && command.has_subcommands() {
        let hidden = command.get_subcommands().all(|sub| sub.is_hide_set());
        command = command.hide(hidden);
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory as _;

    #[test]
    fn review_coreview_commands_map_to_expected_actions_and_openings() {
        assert_eq!(action(&["review", "read"]), Some(Action::ArtifactRead));
        assert_eq!(action(&["review", "reply"]), Some(Action::Stamp));
        assert_eq!(action(&["review", "owner-approve"]), Some(Action::Stamp));

        let read_matches = crate::Cli::command()
            .try_get_matches_from(["instrukt", "review", "read", "--pull", "7"])
            .unwrap();
        let read_spec = describe(&read_matches).unwrap();
        assert!(read_spec.read_only);
        assert_eq!(read_spec.opening, Opening::Read);

        let reply_matches = crate::Cli::command()
            .try_get_matches_from([
                "instrukt",
                "review",
                "reply",
                "--pull",
                "7",
                "--body",
                "ok",
                "--ask-owner",
            ])
            .unwrap();
        let reply_spec = describe(&reply_matches).unwrap();
        assert!(!reply_spec.read_only);
        assert_eq!(reply_spec.opening, Opening::Write);

        let approve_matches = crate::Cli::command()
            .try_get_matches_from([
                "instrukt",
                "review",
                "owner-approve",
                "--pull",
                "7",
                "--head",
                &"a".repeat(40),
                "--comment",
                "issue-comment:1",
            ])
            .unwrap();
        let approve_spec = describe(&approve_matches).unwrap();
        assert!(!approve_spec.read_only);
        assert_eq!(approve_spec.opening, Opening::Write);
    }

    #[test]
    fn events_alert_maps_to_operator_alert_and_write_opening() {
        assert_eq!(action(&["events", "alert"]), Some(Action::OperatorAlert));
        let matches = crate::Cli::command()
            .try_get_matches_from([
                "instrukt",
                "events",
                "alert",
                "--episode",
                "host-upgrade:0.2.0",
                "--summary",
                "Host binary upgrade required",
            ])
            .unwrap();
        let spec = describe(&matches).unwrap();
        assert!(!spec.read_only);
        assert_eq!(spec.opening, Opening::Write);
        // Free-form alert starts without a subject so caller-resolution errors
        // never leak an unverified focused-curator operand.
        let mut cmd = governed_classification(&spec, &matches).unwrap();
        assert_eq!(cmd.subject, None);
        populate_alert_subject(&mut cmd, &matches, None);
        assert_eq!(cmd.subject.as_deref(), Some("host-upgrade:0.2.0"));

        let digest_matches = crate::Cli::command()
            .try_get_matches_from(["instrukt", "events", "alert", "--feedback-digest"])
            .unwrap();
        let digest_spec = describe(&digest_matches).unwrap();
        assert!(!digest_spec.read_only);
        assert_eq!(digest_spec.opening, Opening::Write);
        assert_eq!(
            governed_classification(&digest_spec, &digest_matches)
                .and_then(|cmd| cmd.subject)
                .as_deref(),
            Some(instrukt_runner::standing::FEEDBACK_DIGEST_EPISODE)
        );
        assert!(
            crate::Cli::command()
                .try_get_matches_from([
                    "instrukt",
                    "events",
                    "alert",
                    "--feedback-digest",
                    "--episode",
                    "other",
                ])
                .is_err()
        );
        assert!(
            crate::Cli::command()
                .try_get_matches_from([
                    "instrukt",
                    "events",
                    "alert",
                    "--feedback-digest",
                    "--summary",
                    "other",
                ])
                .is_err()
        );
        assert!(
            crate::Cli::command()
                .try_get_matches_from(["instrukt", "events", "alert"])
                .is_err()
        );
    }

    #[test]
    fn flag_dependent_descriptors_override_expected_properties() {
        let install = describe(
            &crate::Cli::command()
                .try_get_matches_from(["instrukt", "install"])
                .unwrap(),
        )
        .unwrap();
        assert_eq!(install.action, Action::InstallationWrite);
        assert_eq!(
            install.activity,
            Activity::Governed(GovernedAction::Install)
        );
        assert_eq!(install.opening, Opening::Boundary);
        assert!(!install.read_only);
        assert!(!install.strict_inspection);

        let install_check = describe(
            &crate::Cli::command()
                .try_get_matches_from(["instrukt", "install", "--check"])
                .unwrap(),
        )
        .unwrap();
        assert_eq!(install_check.action, Action::InstallationRead);
        assert_eq!(install_check.activity, Activity::Excluded);
        assert_eq!(install_check.opening, Opening::Diagnostic);
        assert!(install_check.read_only);
        assert!(install_check.strict_inspection);

        let render_check = describe(
            &crate::Cli::command()
                .try_get_matches_from(["instrukt", "docs", "render", "--check"])
                .unwrap(),
        )
        .unwrap();
        assert_eq!(render_check.action, Action::DocsRead);
        assert_eq!(render_check.opening, Opening::Quiet);
        assert!(render_check.repository_local);
        assert!(render_check.untraced);

        let init_company = describe(
            &crate::Cli::command()
                .try_get_matches_from(["instrukt", "init", "--company", "acme"])
                .unwrap(),
        )
        .unwrap();
        assert!(init_company.company_init);
        assert_eq!(init_company.opening, Opening::Quiet);

        let unapproved_bug = describe(
            &crate::Cli::command()
                .try_get_matches_from(["instrukt", "bugs", "report", "broken"])
                .unwrap(),
        )
        .unwrap();
        assert!(unapproved_bug.read_only);
        assert_eq!(unapproved_bug.opening, Opening::Read);

        let approved_bug = describe(
            &crate::Cli::command()
                .try_get_matches_from(["instrukt", "bugs", "report", "broken", "--approved"])
                .unwrap(),
        )
        .unwrap();
        assert!(!approved_bug.read_only);
        assert_eq!(approved_bug.opening, Opening::Write);

        let coverage_read = describe(
            &crate::Cli::command()
                .try_get_matches_from(["instrukt", "specs", "coverage"])
                .unwrap(),
        )
        .unwrap();
        assert!(coverage_read.read_only);
        assert_eq!(coverage_read.opening, Opening::Read);

        let coverage_write = describe(
            &crate::Cli::command()
                .try_get_matches_from(["instrukt", "specs", "coverage", "--update-baseline"])
                .unwrap(),
        )
        .unwrap();
        assert!(!coverage_write.read_only);
        assert_eq!(coverage_write.opening, Opening::Write);
    }
}
