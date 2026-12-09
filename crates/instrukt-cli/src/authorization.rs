//! One command/action catalog shared by admission and role-aware help.
mod _activity;

pub use _activity::{
    classify_error, governed_classification, is_version_refusal, resolve_entry_scope,
};

use crate::{context::Ctx, wiring};
use clap::{ArgMatches, Command};
use instrukt_core::home::Opening;
use instrukt_core::{
    capabilities::{Action, Assignment, Capabilities, RoleClass, Scope},
    config::{Agents, Configuration},
    ids::{ProjectSlug, SessionRef},
};
use instrukt_todos::activity::{GovernedAction, OutcomeCode};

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

pub fn action(path: &[&str]) -> Option<Action> {
    use Action::*;
    Some(match path {
        ["status"] => ConfigRead,
        ["bugs", "suppressions" | "list"] => TodoRead,
        ["bugs", "report"] => BugReport,
        ["bugs", "suppress" | "unsuppress"] => TodoWrite,
        ["docs", "fold" | "render" | "skills"] => DocsWrite,
        [
            "docs",
            "index" | "get" | "schema" | "validate" | "units" | "budget",
        ] => DocsRead,
        ["workspace", "show" | "list"] => WorkspaceRead,
        ["workspace", "init" | "update" | "record" | "rm" | "restore"] => WorkspaceWrite,
        ["todo", "list" | "show"] => TodoRead,
        ["todo", "artifacts", "list" | "read" | "diff"] => ArtifactRead,
        ["todo", "artifacts", "write"] => ArtifactWrite,
        ["todo", "stamp"] => Stamp,
        ["todo", "work" | "reply"] => TodoOrchestration,
        ["todo", "attempt" | "bind"] => AssignmentWrite,
        ["todo", "deliver"] => Integration,
        [
            "todo",
            "create" | "update" | "freeze" | "unfreeze" | "remove" | "reactivate",
        ] => TodoWrite,
        ["company", "list"] => ConfigRead,
        ["company", "reply" | "status" | "message" | "targets"] => CompanyReply,
        ["sessions", "list"] => SessionObserve,
        ["history", "search" | "show" | "extract" | "maintain"] => HistoryRead,
        ["events", "bind"] => StandingBind,
        ["events", "alert"] => OperatorAlert,
        ["events", "raise"] => AttentionRaise,
        ["events", "list" | "schema" | "status" | "dead-letters"] => EventsRead,
        ["agents", "list" | "availability"] => AgentsRead,
        ["agents", "status"] => AgentsWrite,
        ["config", "get" | "show" | "validate" | "schema"] => ConfigRead,
        ["config", "init" | "patch"] => ConfigWrite,
        ["secrets", "set" | "generate"] => SecretsWrite,
        ["hooks", "status"] => RepositoryRead,
        ["hooks", "install" | "remove"] | ["init"] | ["dev-seed"] => RepositoryWrite,
        ["repo", "commit" | "reclaim" | "submit"] | ["hooks", "run"] => CodeCommit,
        ["sync"] => Publication,
        ["specs", "coverage" | "reserve" | "trace"] => CodeCheck,
        [
            "blueprint",
            "affected" | "path" | "query" | "explain" | "status",
        ] => CodeCheck,
        ["eval", "report" | "query"] => EvalRead,
        ["review", "record" | "exempt" | "reply" | "owner-approve"] => Stamp,
        ["review", "show" | "read"] => ArtifactRead,
        ["review", "export" | "import"] => InstallationWrite,
        [
            "mcp",
            "list" | "list-tools" | "call" | "clients" | "discover" | "check-ingress" | "sign-out",
        ] => McpAccess,
        ["is-safe"] => SafetyCheck,
        ["ticks", "status"] | ["backup", "list"] | ["fleet", "members" | "check-removal"] => {
            InstallationRead
        }
        ["install"] | ["backup", "run" | "restore"] => InstallationWrite,
        ["run"] | ["tick"] | ["hooks", "worker"] | ["blueprint", "worker"] | ["webhooks", ..] => {
            RunnerExecute
        }
        _ => return None,
    })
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

/// Whether the command is `instrukt init --company`: adding a company,
/// which addresses a machine-wide object and reads no working directory.
pub fn company_init(matches: &ArgMatches) -> bool {
    let (path, leaf) = command_path(matches);
    path == ["init"] && leaf.try_get_raw("company").ok().flatten().is_some()
}

/// Commands that operate on checkout facts without admitting live
/// configuration or emitting layer notices. Each owns its checkout inputs,
/// which may include project-layer bytes.
pub fn repository_local(matches: &ArgMatches) -> bool {
    matches!(
        command_path(matches).0.as_slice(),
        ["docs", "render" | "skills" | "units" | "budget"] | ["hooks", "run" | "worker" | "status"]
    )
}

/// How each command opens the home (`instrukt_core::home::Opening`),
/// decided here once from the catalog: the diagnostic reads read older
/// configuration converted in memory; the upgrade boundary reaches admission
/// before anything writes or refuses; quiet reads leave stores and their
/// side files as found; other reads refuse older state; everything else
/// writes. A path without an action mapping is a catalog defect, refused
/// rather than given a default.
pub fn opening(matches: &ArgMatches) -> anyhow::Result<Opening> {
    use Opening::*;
    let (path, leaf) = command_path(matches);
    if action(&path).is_none() {
        anyhow::bail!(
            "command `{}` has no action mapping; report this catalog defect",
            path.join(" ")
        );
    }
    Ok(match path.as_slice() {
        ["status"] | ["events", "status"] | ["ticks", "status"] | ["config", "validate"] => {
            Diagnostic
        }
        ["install"] if leaf.get_flag("check") => Diagnostic,
        ["install"] | ["backup", "restore"] => Boundary,
        ["events", "dead-letters"]
        | ["config", "patch"]
        | ["backup", "list" | "run"]
        | ["company", ..]
        | ["history", "search" | "show" | "extract" | "maintain"]
        | ["is-safe"]
        | ["workspace", ..]
        | [
            "docs",
            "render" | "plugin" | "units" | "budget" | "index" | "get" | "schema" | "validate",
        ] => Quiet,
        ["init"] if company_init(matches) => Quiet,
        _ if read_only(matches) || repository_local(matches) || deferred_writing(matches) => Read,
        _ => Write,
    })
}

/// Commands entering without a file logger. Workspace mutations initialize it
/// after admission; workspace reads and documentation checks stay file-free.
pub fn untraced(matches: &ArgMatches) -> bool {
    matches!(
        command_path(matches).0.as_slice(),
        ["docs", "render" | "skills" | "units" | "budget"]
            | ["workspace", ..]
            | ["company", "list"]
    )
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

/// The commands that know only once they run whether they write: `mcp
/// clients` lists read-only in an admin's direct message and materializes
/// registrations for the local operator
/// (`project/instrukt/spec/feature/runner/mcp-access`). They enter reading
/// and turn writing themselves ([`crate::context::Ctx::turn_writing`]).
pub fn deferred_writing(matches: &ArgMatches) -> bool {
    command_path(matches).0 == ["mcp", "clients"]
}

pub fn strict_inspection(matches: &ArgMatches) -> bool {
    let (path, leaf) = command_path(matches);
    matches!(
        path.as_slice(),
        ["events", "status" | "dead-letters"]
            | ["ticks", "status"]
            | ["status"]
            | ["fleet", "members" | "check-removal"]
    ) || (path == ["install"] && leaf.get_flag("check"))
}
/// The owning project a work read names with `--project`: the project whose
/// layer it reads, wherever the caller stands.
pub fn named_project(matches: &ArgMatches) -> Option<ProjectSlug> {
    let (path, leaf) = command_path(matches);
    matches!(
        path.as_slice(),
        ["todo", "list"] | ["bugs", "list" | "suppressions" | "report"]
    )
    .then(|| leaf.get_one::<ProjectSlug>("project").cloned())
    .flatten()
}
pub fn read_only(matches: &ArgMatches) -> bool {
    let (path, leaf) = command_path(matches);
    if path == ["webhooks", "serve"] {
        return true;
    }
    if path == ["install"] {
        return leaf.get_flag("check");
    }
    // A report that is not approved files nothing: it reads, as a listing
    // does.
    if path == ["bugs", "report"] {
        return !leaf.get_flag("approved");
    }
    // A coverage measurement reads; updating its baseline writes.
    if path == ["specs", "coverage"] {
        return !leaf.get_flag("update_baseline");
    }
    matches!(
        path.as_slice(),
        ["status"]
            | ["company", "list"]
            | ["workspace", "show" | "list"]
            | ["bugs", "suppressions" | "list"]
            | ["config", "get" | "show" | "validate" | "schema"]
            | [
                "docs",
                "get" | "index" | "schema" | "validate" | "units" | "budget"
            ]
            | ["events", "list" | "schema" | "status" | "dead-letters"]
            | ["agents", "list" | "availability"]
            | ["hooks", "status"]
            | ["ticks", "status"]
            | ["backup", "list"]
            | ["fleet", "members" | "check-removal"]
            | ["is-safe"]
            | ["sessions", "list"]
            | ["history", "search" | "show"]
            | ["todo", "list" | "show"]
            | ["review", "show" | "read"]
            | ["todo", "artifacts", "list" | "read" | "diff"]
            | ["eval", "query"]
            | ["specs", "trace" | "reserve"]
            | [
                "mcp",
                "list" | "list-tools" | "call" | "discover" | "check-ingress"
            ]
            | [
                "blueprint",
                "status" | "query" | "path" | "explain" | "affected"
            ]
    )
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
    let (path, leaf) = command_path(matches);
    let action = if path == ["install"] && leaf.get_flag("check") {
        Some(Action::InstallationRead)
    } else if path == ["docs", "render"] && leaf.get_flag("check") {
        Some(Action::DocsRead)
    } else {
        action(&path)
    }
    .ok_or_else(|| {
        anyhow::anyhow!(
            "command `{}` has no action mapping; report this catalog defect",
            path.join(" ")
        )
    })?;
    let Some((assignment, grants)) = recorded else {
        return Ok(());
    };
    if company_init(matches) {
        // Adding a company is the operator's: a session bound to a company
        // is refused it whatever its class. Its object is the company's
        // home, machine-wide, which no assignment owns.
        if let Some(company) = &assignment.company {
            return Err(PermissionRefused::new(
                OutcomeCode::CompanyBoundaryRefused,
                format!(
                    "adding a company is the operator's: this session's recorded assignment is company `{company}`'s, so `instrukt init --company` is refused whatever its role, and nothing was created; ask the operator to add the company"
                ),
            )
            .into());
        }
        if grants.class == RoleClass::Focused && !grants.admits(action, false) {
            return Err(PermissionRefused::new(
                OutcomeCode::RoleScopeRefused,
                grants.refusal(action, "init --company"),
            )
            .into());
        }
        return Ok(());
    }
    if path.first() == Some(&"backup") {
        // Home backup is machine-wide and operator-owned: a session bound to a
        // company is refused every `instrukt backup` subcommand regardless of
        // its role class (`roles-and-capabilities`).
        if let Some(company) = &assignment.company {
            return Err(PermissionRefused::new(
                OutcomeCode::CompanyBoundaryRefused,
                format!(
                    "home backup is the operator's: this session's recorded assignment is company `{company}`'s, so `instrukt {}` is refused whatever its role, and nothing was changed; ask the operator to run home backup",
                    path.join(" ")
                ),
            )
            .into());
        }
        if grants.class == RoleClass::Focused && !grants.admits(action, false) {
            return Err(PermissionRefused::new(
                OutcomeCode::RoleScopeRefused,
                grants.refusal(action, &path.join(" ")),
            )
            .into());
        }
        return Ok(());
    }
    if path == ["company", "list"] {
        // Listing companies is the operator's: a session bound to a company is
        // refused it whatever its class, and nothing is read or changed
        // (`company-homes`, Listing; `roles-and-capabilities`).
        if let Some(company) = &assignment.company {
            return Err(PermissionRefused::new(
                OutcomeCode::CompanyBoundaryRefused,
                format!(
                    "listing companies is the operator's: this session's recorded assignment is company `{company}`'s, so `instrukt company list` is refused whatever its role, and nothing was read or changed; ask the operator to list companies"
                ),
            )
            .into());
        }
        if grants.class == RoleClass::Focused && !grants.admits(action, false) {
            return Err(PermissionRefused::new(
                OutcomeCode::RoleScopeRefused,
                grants.refusal(action, "company list"),
            )
            .into());
        }
        return Ok(());
    }
    if path == ["repo", "submit"]
        && let Some(company) = &assignment.company
    {
        return Err(PermissionRefused::new(
            OutcomeCode::CompanyBoundaryRefused,
            format!(
                "company homes submit knowledge proposals through pull-request review (`runner.proposal_approved`), not `instrukt repo submit`: this session's recorded assignment is company `{company}`'s, so `instrukt repo submit` is refused whatever its role, and nothing was recorded or emitted (`project/instrukt/spec/domain/company`)"
            ),
        )
        .into());
    }
    if action == Action::EvalRead {
        check_eval_company(&path, leaf, assignment)?;
    }
    if grants.class != RoleClass::Focused {
        return Ok(());
    }
    // A machine-wide read is owned by no project, so no project layer can
    // change its admission: it is decided before one is read, and a project
    // layer that cannot be read never admits it.
    if matches!(
        action,
        Action::ConfigRead | Action::SafetyCheck | Action::InstallationRead
    ) {
        if !grants.admits(action, false) {
            return Err(PermissionRefused::new(
                OutcomeCode::RoleScopeRefused,
                grants.refusal(action, &path.join(" ")),
            )
            .into());
        }
        return Ok(());
    }
    // Reclaiming acts on the worktree the assignment records, wherever the
    // caller stands: nothing of the caller's directory is read for it.
    let reclaim = path == ["repo", "reclaim"];
    let config = if repository_local(matches) || reclaim {
        None
    } else {
        Some(Configuration::load_at(&ctx.home, &ctx.cwd)?)
    };
    let project = match &config {
        Some(config) => config.project()?,
        None if reclaim => None,
        None => root_project(ctx)?,
    };
    let in_project = assignment.project.is_some() && assignment.project == project;
    // Clap's parsed identifiers retain their types; raw values are used only as target addresses.
    let raw = |name: &str| {
        leaf.try_get_raw(name)
            .ok()
            .flatten()
            .and_then(|mut v| v.next())
            .and_then(|v| v.to_str())
    };
    let target = raw("todo").or_else(|| raw("slug"));
    let todo_action = matches!(
        action,
        Action::TodoRead
            | Action::TodoWrite
            | Action::ArtifactRead
            | Action::ArtifactWrite
            | Action::Stamp
            | Action::AssignmentWrite
            | Action::Integration
            | Action::TodoOrchestration
    );
    let own_todo = match (target.filter(|_| todo_action), project.as_ref()) {
        (Some(target), Some(project)) => {
            instrukt_todos::work::target_identity(&ctx.home, project.as_str(), target)?.as_ref()
                == assignment.todo.as_ref()
                && assignment.todo.is_some()
        }
        _ => false,
    };
    let workspace = if reclaim {
        assignment.workspace.is_some()
    } else {
        recorded_workspace_is_cwd(ctx, assignment)
    };
    use Action::*;
    let reviewer_post_attempt = in_project
        && is_reviewer_role(&ctx.home, assignment.role.as_str())?
        && ((path == ["todo", "stamp"]
            && raw("phase") == Some("build_review")
            && raw("commit").is_some())
            || (path == ["todo", "artifacts", "write"]
                && raw("name") == Some(instrukt_todos::evidence::artifact_names::REVIEW_FINDINGS)));
    let owned = match action {
        // Review evidence addresses the project the caller stands in.
        ArtifactRead | Stamp if path.first() == Some(&"review") => in_project,
        ArtifactWrite | Stamp if reviewer_post_attempt => true,
        ArtifactRead | ArtifactWrite | Stamp | AssignmentWrite | Integration
        | TodoOrchestration => own_todo,
        TodoRead | TodoWrite => {
            if path == ["todo", "create"] {
                in_project
            } else {
                own_todo
            }
        }
        // A report addresses the project it names, or the one the caller
        // stands in; at `own` that is the assignment's project.
        BugReport => {
            let named = raw("project")
                .map(instrukt_core::ids::ProjectSlug::parse)
                .transpose()?;
            assignment.project.is_some() && assignment.project == named.or_else(|| project.clone())
        }
        CodeCommit | DocsWrite | RepositoryWrite => workspace,
        Publication => in_project,
        SessionObserve => true,
        CompanyReply => assignment.company.is_some(),
        // A raise belongs to the project the assignment works in; the
        // command itself refuses every other project.
        AttentionRaise => assignment.project.is_some(),
        // Operator alerts belong exclusively to standing sessions bound to a
        // procedure (not todo workers, todo orchestrators, or conversations).
        OperatorAlert => assignment.procedure.is_some() && assignment.todo.is_none(),
        // `own` reaches the servers of the assignment's own company, which
        // are all that company's sessions see; a machine-wide server that
        // carries a login is a machine-wide object no assignment owns.
        McpAccess => {
            assignment.company.is_some()
                && raw("company").is_none_or(|asked| {
                    assignment.company.as_ref().map(|own| own.as_str()) == Some(asked)
                })
        }
        StandingBind => {
            if let Some(procedure) = assignment
                .procedure
                .as_ref()
                .filter(|id| Some(id.as_str()) == raw("procedure"))
                && let Some(config) = &config
            {
                match instrukt_runner::standing::binding_home(
                    &ctx.home,
                    config,
                    procedure,
                    raw("reservation"),
                    raw("company")
                        .map(instrukt_core::ids::ProjectSlug::parse)
                        .transpose()?
                        .as_ref(),
                )? {
                    instrukt_runner::standing::BindingHome::Project(project) => {
                        assignment.project.as_ref() == Some(&project)
                    }
                    instrukt_runner::standing::BindingHome::Platform => assignment.platform,
                    instrukt_runner::standing::BindingHome::Company(company) => {
                        assignment.company.as_ref() == Some(&company)
                    }
                }
            } else {
                false
            }
        }
        EvalRead => assignment.company.is_some() || in_project,
        _ => false,
    };
    if !grants.admits(action, owned) {
        let mut refusal = grants.refusal(
            action,
            &format!(
                "{}{}",
                path.join(" "),
                target.map(|s| format!(" ({s})")).unwrap_or_default()
            ),
        );
        if reclaim && (assignment.todo.is_none() || assignment.workspace.is_none()) {
            refusal.push_str(&format!(
                "; reclaiming acts on the todo worktree an assignment records, and this session's assignment records none: {}",
                crate::commands::repository::reclaim_door(Some(assignment))
            ));
        }
        let code = if grants.scope(action) == Some(Scope::Own) && !owned {
            OutcomeCode::ObjectClaimRefused
        } else {
            OutcomeCode::RoleScopeRefused
        };
        return Err(PermissionRefused::new(code, refusal).into());
    }
    Ok(())
}

/// Confines a company-assigned caller's `eval-read` (`eval query`, `eval report`)
/// to its own company on this computer, regardless of role class
/// (`project/instrukt/spec/feature/configuration/roles-and-capabilities`).
fn check_eval_company(
    path: &[&str],
    leaf: &ArgMatches,
    assignment: &Assignment,
) -> anyhow::Result<()> {
    let Some(own) = &assignment.company else {
        return Ok(());
    };
    let raw_first = |name: &str| {
        leaf.try_get_raw(name)
            .ok()
            .flatten()
            .and_then(|mut v| v.next())
            .and_then(|v| v.to_str())
    };
    let has_any = |name: &str| {
        leaf.try_get_raw(name)
            .ok()
            .flatten()
            .is_some_and(|mut v| v.next().is_some())
    };
    if let Some(project) = raw_first("project") {
        return Err(PermissionRefused::new(
            OutcomeCode::CompanyBoundaryRefused,
            format!(
                "evaluation reads for a company session are confined to company `{own}`: this session's recorded assignment is company `{own}`'s, so `instrukt {} --project {project}` is refused whatever its role",
                path.join(" ")
            ),
        )
        .into());
    }
    if let Some(asked) = raw_first("company")
        && asked != own.as_str()
    {
        return Err(PermissionRefused::new(
            OutcomeCode::CompanyBoundaryRefused,
            format!(
                "evaluation reads for a company session are confined to company `{own}`: this session's recorded assignment is company `{own}`'s, so `instrukt {} --company {asked}` is refused whatever its role",
                path.join(" ")
            ),
        )
        .into());
    }
    if has_any("computers") || has_any("computer") {
        return Err(PermissionRefused::new(
            OutcomeCode::CompanyBoundaryRefused,
            format!(
                "evaluation reads for a company session stay on this computer: this session's recorded assignment is company `{own}`'s, so `--computer` on `instrukt {}` is refused whatever its role",
                path.join(" ")
            ),
        )
        .into());
    }
    Ok(())
}

/// Workspace admission consumes the exact address execution will use.
pub fn check_workspace_with_caller(
    _ctx: &Ctx,
    matches: &ArgMatches,
    scope: &instrukt_core::workspace::Scope,
    recorded: Option<&Recorded>,
) -> anyhow::Result<()> {
    let (path, _) = command_path(matches);
    let action =
        action(&path).ok_or_else(|| anyhow::anyhow!("workspace command has no action mapping"))?;
    let Some((assignment, grants)) = recorded else {
        return Ok(());
    };
    if let Some(company) = &assignment.company {
        return Err(PermissionRefused::new(
            OutcomeCode::CompanyBoundaryRefused,
            format!(
                "living workspaces are the operator's: this session's recorded assignment is company `{company}`'s, so `instrukt {}` is refused whatever its role, and nothing was changed; ask the operator to manage workspaces",
                path.join(" ")
            ),
        )
        .into());
    }
    let owned = matches!(scope, instrukt_core::workspace::Scope::Project(project) if assignment.project.as_ref() == Some(project));
    if !grants.admits(action, owned) {
        let code = if grants.scope(action) == Some(Scope::Own) && !owned {
            OutcomeCode::ObjectClaimRefused
        } else {
            OutcomeCode::RoleScopeRefused
        };
        return Err(PermissionRefused::new(
            code,
            grants.refusal(action, &format!("{} ({scope})", path.join(" "))),
        )
        .into());
    }
    Ok(())
}

/// Whether `role` selects the configured reviewer GitHub App in `agents.yaml`
/// (e.g. `build-reviewer`, `commit-reviewer`).
fn is_reviewer_role(home: &instrukt_core::home::Home, role: &str) -> anyhow::Result<bool> {
    let inspection = home.opened(Opening::Diagnostic);
    let agents = Agents::load(&inspection)?;
    let reviewer_app = agents
        .roles
        .get(instrukt_core::config::REVIEW_ROLE)
        .and_then(|entry| entry.github_app.as_deref());
    let caller_app = agents
        .roles
        .get(role)
        .and_then(|entry| entry.github_app.as_deref());
    Ok(reviewer_app.is_some() && caller_app == reviewer_app)
}

/// Whether the caller stands in the workspace its assignment records: the
/// repository root of its working directory is that workspace.
fn recorded_workspace_is_cwd(ctx: &Ctx, assignment: &Assignment) -> bool {
    assignment.workspace.as_ref().is_some_and(|workspace| {
        workspace
            .canonicalize()
            .ok()
            .zip(
                instrukt_core::git::run(&ctx.cwd, ["rev-parse", "--show-toplevel"])
                    .ok()
                    .and_then(|root| std::path::Path::new(root.trim()).canonicalize().ok()),
            )
            .is_some_and(|(workspace, root)| root == workspace)
    })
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
        if caps.class == RoleClass::Focused && scope.is_none() {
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
        assert!(read_only(&read_matches));
        assert_eq!(opening(&read_matches).unwrap(), Opening::Read);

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
        assert!(!read_only(&reply_matches));
        assert_eq!(opening(&reply_matches).unwrap(), Opening::Write);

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
        assert!(!read_only(&approve_matches));
        assert_eq!(opening(&approve_matches).unwrap(), Opening::Write);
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
        assert!(!read_only(&matches));
        assert_eq!(opening(&matches).unwrap(), Opening::Write);
    }
}
