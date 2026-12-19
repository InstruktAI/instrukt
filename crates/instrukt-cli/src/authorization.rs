//! One command/action catalog shared by admission and role-aware help.
mod _activity;

pub use _activity::{
    classify_error, governed_classification, is_version_refusal, resolve_entry_scope,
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
        [
            "company",
            "reply" | "status" | "message" | "members" | "channels",
        ]
        | ["company", "scheduled", "list" | "cancel"] => CompanyReply,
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
        ["feedback"] => FeedbackSubmit,
        ["ticks", "status"] | ["backup", "list"] | ["fleet", "members" | "check-removal"] => {
            InstallationRead
        }
        ["install"] | ["install-self"] | ["backup", "run" | "restore"] => InstallationWrite,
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
        _ if read_only(matches) || repository_local(matches) => Read,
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
    let raw = |name: &str| {
        leaf.try_get_raw(name)
            .ok()
            .flatten()
            .and_then(|mut values| values.next())
            .and_then(|v| v.to_str())
    };
    let address = raw("todo").or_else(|| raw("slug"));
    let target = match (path.as_slice(), address) {
        (["init"], _) if company_init(matches) => TargetAddress::CompanyInit,
        (["backup", ..], _) => TargetAddress::Backup,
        (["repo", "reclaim"], _) => TargetAddress::Reclaim,
        (["review", ..], _) => TargetAddress::Review,
        (["bugs", "report"], _) => TargetAddress::Report(leaf.get_one("project")),
        (["mcp", ..], _) => TargetAddress::Mcp(raw("company")),
        (["events", "bind"], _) => TargetAddress::Bind(BindingRequest {
            procedure: leaf
                .get_one("procedure")
                .context("missing binding procedure")?,
            reservation: raw("reservation"),
            company: leaf.get_one("company"),
        }),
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
        _ if repository_local(matches) => TargetAddress::RepositoryLocal,
        _ => TargetAddress::Checkout,
    };
    check_target(ctx, recorded, action, target, || match target {
        TargetAddress::CompanyInit => "init --company".into(),
        _ => match address {
            Some(name) => format!("{} ({name})", path.join(" ")),
            None => path.join(" "),
        },
    })?;
    if is_refused_curator_free_form_alert(&path, leaf, recorded) {
        return Err(PermissionRefused::new(
            OutcomeCode::RoleScopeRefused,
            standing::FOCUSED_CURATOR_ALERT_REFUSAL,
        )
        .into());
    }
    Ok(())
}

fn is_refused_curator_free_form_alert(
    path: &[&str],
    leaf: &ArgMatches,
    recorded: Option<&Recorded>,
) -> bool {
    path == ["events", "alert"]
        && !leaf.get_flag("feedback_digest")
        && recorded.is_some_and(|(assignment, caps)| {
            standing::is_focused_feedback_curator(assignment, caps)
        })
}

/// Whether `matches` carries a free-form `--episode` operand from a focused
/// feedback curator that must be discarded before activity recording.
pub fn discard_curator_alert_subject(matches: &ArgMatches, recorded: Option<&Recorded>) -> bool {
    let (path, leaf) = command_path(matches);
    is_refused_curator_free_form_alert(&path, leaf, recorded)
}

/// Workspace admission consumes the exact address execution will use.
pub fn check_workspace_with_caller(
    ctx: &Ctx,
    matches: &ArgMatches,
    scope: &instrukt_core::workspace::Scope,
    recorded: Option<&Recorded>,
) -> anyhow::Result<()> {
    let (path, _) = command_path(matches);
    let action =
        action(&path).ok_or_else(|| anyhow::anyhow!("workspace command has no action mapping"))?;
    check_target(
        ctx,
        recorded,
        action,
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
    let code = match reason {
        Refusal::RoleScope => OutcomeCode::RoleScopeRefused,
        Refusal::ObjectClaim => OutcomeCode::ObjectClaimRefused,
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

        let digest_matches = crate::Cli::command()
            .try_get_matches_from(["instrukt", "events", "alert", "--feedback-digest"])
            .unwrap();
        assert!(!read_only(&digest_matches));
        assert_eq!(opening(&digest_matches).unwrap(), Opening::Write);
        assert_eq!(
            governed_classification(&digest_matches)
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
}
