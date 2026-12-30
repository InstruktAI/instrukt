//! `instrukt` — the single binary of every module.
//!
//! This file is the composition root: it parses the command line, builds
//! the invocation context and hands each command to its context's command
//! module under `commands/`.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "unit tests build their scratch trees directly"
    )
)]

mod authorization;
mod clock;
mod commands;
mod connectors;
mod context;
mod diagnostics;
mod output;
mod runtimes;
mod wiring;

use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};

use crate::commands::{
    agents, backup, blueprint, bugs, company, config, docs, eval, events, feedback, fleet,
    helpdesk, history, ingress, is_safe, jail, mcp, repository, review, runner, secrets, specs,
    sync, todo, webhooks, workspace,
};
use crate::context::Ctx;
use instrukt_core::home::Opening;

/// Context engineering for coding agents.
#[derive(Debug, Parser)]
#[command(name = "instrukt", version = instrukt_core::BUILD_VERSION, propagate_version = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Args)]
struct InstallSelfArgs {
    /// Absolute destination path for the installed `instrukt` executable.
    #[arg(long)]
    destination: std::path::PathBuf,
}

#[derive(Debug, Subcommand)]
enum Command {
    #[command(hide = true)]
    DevSeed,
    #[command(hide = true)]
    InstallSelf(InstallSelfArgs),
    /// Read computer/repository setup, adoption and publication before changing instrukt.
    Status(commands::status::StatusArgs),
    /// Park, inspect and remove known-issue dispositions for the log bug hunter.
    Bugs(bugs::BugsArgs),
    /// Configured profiles and expiring profile/model availability.
    Agents(agents::AgentsArgs),
    /// Reach the MCP servers declared for this caller: list them, list one's
    /// tools, call a tool.
    Mcp(mcp::McpArgs),
    /// List companies on this computer, and send replies, outreach, and progress updates for company conversations.
    Company(company::CompanyArgs),
    /// Store or generate protected machine-local secrets.
    Secrets(secrets::SecretsArgs),
    /// Read, edit, initialize and validate `instrukt.yaml`.
    Config(config::ConfigArgs),
    /// Validate, list and read documentation snippets.
    Docs(docs::DocsArgs),
    /// Create, discover and continue scoped living workspaces.
    Workspace(workspace::WorkspaceArgs),
    /// Publish the current project's committed docs into the home.
    Sync(sync::SyncArgs),
    /// Adopt instrukt in the current git repository.
    Init(repository::InitArgs),
    /// Install, remove, inspect and run instrukt's git hook sections.
    Hooks(repository::HooksArgs),
    /// Attributed commits and reclaimed build output in the acting agent's authoring worktree.
    Repo(repository::RepoArgs),
    /// Use-case coverage, reservation and trace.
    Specs(specs::SpecsArgs),
    /// Structural graph queries (blueprint module).
    Blueprint(blueprint::BlueprintArgs),
    /// The work record and workflow (todos module).
    Todo(todo::TodoArgs),
    /// Evaluation reports and read-only queries over recorded evidence.
    Eval(eval::EvalArgs),
    /// Independent review evidence of exact commits, and moving it between computers.
    Review(review::ReviewArgs),
    /// Discover producer-declared event types and their schemas.
    Events(events::EventsArgs),
    /// Extract and search retained conversations across computers.
    History(history::HistoryArgs),
    /// Internal signed loopback webhook receiver (installation is separate).
    Webhooks(webhooks::WebhooksArgs),
    /// Operator-side Cloudflare Tunnel provisioning and revocation for isolated company guests.
    Ingress(ingress::IngressArgs),
    /// Run the runner until stopped.
    Run(runner::RunArgs),
    /// One runner wake-up, as the OS scheduler invokes it.
    Tick(runner::TickArgs),
    /// Scheduled tick status.
    Ticks(runner::TicksArgs),
    /// The developer's computers: fleet membership, and which projects each can build.
    Fleet(fleet::FleetArgs),
    /// Inspect active and settled native runtime threads.
    Sessions(runner::SessionsArgs),
    /// Converge/check machine backup timer, module infrastructure, and macOS local speech-to-text server across adopted projects and company homes; repair with the same command.
    ///
    /// It is also the upgrade of a home an earlier release left behind: owned
    /// stores and machine configuration older than this build, which every
    /// other command refuses and the diagnostic reads report, are backed up
    /// under the home's `backups/` and then migrated, and only then is a
    /// registered runner service restarted onto the migrated home.
    Install(runner::InstallArgs),
    /// Encrypted offsite backup, generation listing and guarded restore of this instrukt home.
    Backup(backup::BackupArgs),
    /// Check whether untrusted text is safe (free of prompt injection) before reading it.
    IsSafe(is_safe::IsSafeArgs),
    /// Submit one generalized, plain-text product feedback observation to the machine's configured collector (off by default).
    Feedback(feedback::FeedbackArgs),
    /// Inspect and exercise jailed stranger-facing procedure execution on this guest.
    Jail(jail::JailArgs),
    /// Export or erase stranger-facing help-desk records in `state/helpdesk.db`.
    Helpdesk(helpdesk::HelpdeskArgs),
}

fn main() -> ExitCode {
    diagnostics::install_panic_hook();
    instrukt_outside::http::ensure_crypto_provider();
    // The connector kinds and runtime adapters this binary supports reach
    // configuration before anything reads it.
    instrukt_core::config::install_connector_declarations(&connectors::DECLARATIONS);
    instrukt_core::config::install_runtime_declarations(&runtimes::DECLARATIONS);
    if let Err(error) = instrukt_core::fsx::fence(&instrukt_core::config::Env::from_process()) {
        eprintln!("instrukt: {error}");
        return ExitCode::from(instrukt_core::fsx::FENCE_EXIT);
    }
    let code = run();
    // A write refused at the fence ends the binary with the fence's own
    // status, whatever the refused operation's caller made of it.
    if instrukt_core::fsx::fence_refused() {
        return ExitCode::from(instrukt_core::fsx::FENCE_EXIT);
    }
    code
}

fn run() -> ExitCode {
    let matches = match Cli::command().try_get_matches() {
        Ok(matches) => matches,
        Err(error) if error.kind() == clap::error::ErrorKind::DisplayHelp => {
            let result = (|| -> anyhow::Result<Option<clap::Error>> {
                let ctx = Ctx::open(Opening::Quiet)?;
                let Some((assignment, caps)) = authorization::caller(&ctx)? else {
                    return Ok(None);
                };
                let command = authorization::help(Cli::command(), &mut Vec::new(), &caps)
                    .after_help(format!("Role: {} · class: {}. Scope comes from assignment {}. Object claims, phase and writer constraints apply.\nUsual capabilities: {}",assignment.role,caps.class.name(),assignment.key,caps.describe()));
                Ok(command.try_get_matches().err())
            })();
            return match result {
                Ok(Some(role_help)) => role_help.exit(),
                Ok(None) => error.exit(),
                Err(error) => report(&error),
            };
        }
        Err(error) => error.exit(),
    };
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(error) => error.exit(),
    };
    // Narrow release-only self-installation bootstrap used by `scripts/install.sh`
    // on macOS: runs before home/schema/logging admission so fresh machines and
    // breaking upgrades can stage, sign, verify, and replace the binary cleanly.
    if let Command::InstallSelf(args) = &cli.command {
        return run_install_self(args);
    }
    if matches!(&cli.command, Command::Workspace(_))
        || matches!(&cli.command, Command::Company(args) if args.is_list())
    {
        diagnostics::file_free();
    }
    // A machine configuration that cannot be loaded stops every command;
    // `config validate --global` names the file's own problem.
    if let Some(code) = unloadable_machine_layer(&matches) {
        return code;
    }
    let command_spec = match authorization::describe(&matches) {
        Ok(spec) => spec,
        Err(error) => return report(&error),
    };
    let opening = command_spec.opening;
    if opening.older_documents() == instrukt_core::home::OlderDocuments::Refuse {
        let home = match instrukt_core::home::Home::from_env() {
            Ok(home) => home,
            Err(error) => return report(&error.into()),
        };
        if let Err(error) = instrukt_core::config::Agents::check_current(&home) {
            return report(&error.into());
        }
    } else if opening == Opening::Diagnostic && !matches!(&cli.command, Command::Install(_)) {
        let home = match instrukt_core::home::Home::from_env() {
            Ok(home) => home,
            Err(error) => return report(&error.into()),
        };
        match instrukt_core::config::Agents::inspection_notice(&home.opened(opening)) {
            Ok(Some(notice)) => eprintln!("instrukt: {notice}"),
            Ok(None) => {}
            // Diagnostics must still run so validation can report unreadable documents.
            Err(error) => tracing::debug!(event="inspection_notice_unavailable",%error),
        }
    }
    if let Command::Status(args) = &cli.command {
        return match Ctx::open(Opening::Diagnostic).and_then(|mut ctx| {
            let caller_error = match authorization::check(&ctx, &matches) {
                Ok(()) => None,
                Err(error) if error.is::<authorization::PermissionRefused>() => return Err(error),
                Err(error) => Some(error.to_string()),
            };
            commands::status::run(args, &mut ctx, caller_error)
        }) {
            Ok(code) => code,
            Err(error) => report(&error),
        };
    }
    let mut activated = if matches!(&cli.command,Command::Webhooks(args) if args.managed()) {
        let mut ctx = match Ctx::open(Opening::Quiet) {
            Ok(ctx) => ctx,
            Err(error) => return report(&error),
        };
        if let Err(error) = authorization::check(&ctx, &matches) {
            return report(&error);
        }
        ctx.receiver = match instrukt_runner::webhooks::prepare_activation(&ctx.home) {
            Ok(receiver) => Some(receiver),
            Err(error) => return report(&error.into()),
        };
        Some(ctx)
    } else {
        None
    };
    if !command_spec.strict_inspection
        && !command_spec.untraced
        && let Err(err) = init_tracing(&cli.command)
    {
        return report(&err);
    }
    let deferred_patch = matches
        .subcommand()
        .is_some_and(|(name, args)| name == "config" && args.subcommand_name() == Some("patch"));
    let agents_patch = matches.subcommand().is_some_and(|(name, args)| {
        name == "config"
            && args
                .subcommand_matches("patch")
                .is_some_and(|patch| patch.get_flag("agents"))
    });
    // Adding a company reads no working directory and converges nothing
    // before its caller is admitted (`project-initialization`, Adding a
    // company).
    let company_init = command_spec.company_init;
    let mut ctx = match activated.take().map_or_else(|| Ctx::open(opening), Ok) {
        Ok(ctx) => ctx,
        Err(err) => return report(&err),
    };
    let workspace_scope = match &cli.command {
        Command::Workspace(args) => match args.resolve_scope(&ctx.cwd) {
            Ok(scope) => Some(scope),
            Err(error) => return report(&error),
        },
        _ => None,
    };
    // The diagnostic reads report what an older machine-owned document
    // converts to; every other read refuses it instead. The reads that show
    // the agents file report a recognised copy of earlier shipped defaults,
    // which the next writing command removes.
    let diagnostic = opening == Opening::Diagnostic && !matches!(&cli.command, Command::Install(_));
    let shows_agents = command_spec.read_only
        && matches.subcommand().is_some_and(|(name, args)| {
            name == "agents"
                || (name == "config"
                    && (args.subcommand_name() == Some("show")
                        || args
                            .subcommand_matches("get")
                            .is_some_and(|get| get.get_flag("agents"))))
        });
    if diagnostic || shows_agents {
        let notice_result = (|| -> anyhow::Result<()> {
            if shows_agents
                && let Some(notice) = instrukt_core::config::Agents::inspection_notice(&ctx.home)?
            {
                eprintln!("instrukt: {notice}");
            }
            if !diagnostic {
                return Ok(());
            }
            let mut layers = vec![instrukt_core::config::Layer::Global];
            // A read naming its owning project reads that project's layer,
            // wherever the caller stands; one this computer does not record is
            // refused by the command itself.
            let root = match authorization::named_project(&command_spec, &matches) {
                Some(named) => {
                    instrukt_core::publication::PublishedRecord::load(&ctx.home, &named)?
                        .map(|record| record.checkout)
                }
                None => instrukt_core::git::worktree_root(&ctx.cwd)?,
            };
            if let Some(root) = root {
                layers.push(instrukt_core::config::Layer::Project(root));
            }
            if let Command::Config(config_args) = &cli.command
                && let Some(company) = config_args.validated_company()
            {
                layers.push(instrukt_core::config::Layer::company_at(
                    &ctx.home, company, &ctx.cwd,
                )?);
            }
            for layer in layers {
                if let Some(notice) =
                    instrukt_core::config::inspect_layer(&ctx.home, &layer)?.migration
                {
                    eprintln!("instrukt: {notice}");
                }
            }
            Ok(())
        })();
        // An inspection reports a configuration it cannot read itself; a
        // notice about converting it does not stand in its way.
        match notice_result {
            Ok(()) => {}
            Err(error)
                if command_spec.strict_inspection
                    || matches.subcommand_name() == Some("company") =>
            {
                tracing::debug!(event = "inspection_notice_unavailable", %error);
            }
            Err(error) => return report(&error),
        }
    }
    let mut governed = authorization::governed_classification(&command_spec, &matches);
    // As for `instrukt status`: an inspection whose caller cannot be
    // determined still runs, and a refused permission still refuses it.
    let (caller_session, caller_recorded) = match authorization::caller_identity(&ctx) {
        Ok(identity) => identity,
        Err(error) if command_spec.strict_inspection => {
            tracing::debug!(event = "inspection_caller_undetermined", %error);
            (None, None)
        }
        Err(error) => {
            if let Some(cmd) = &governed
                && !authorization::is_version_refusal(&error)
            {
                let (outcome, code) = authorization::classify_error(&error);
                RecordContext {
                    ctx: &ctx,
                    matches: &matches,
                    workspace_scope: workspace_scope.as_ref(),
                    caller_session: None,
                    caller_recorded: None,
                }
                .record(cmd, outcome, Some(code));
            }
            return report(&error);
        }
    };
    if let Some(cmd) = governed.as_mut() {
        authorization::populate_alert_subject(cmd, &matches, caller_recorded.as_ref());
    }
    let admission = match &workspace_scope {
        Some(scope) => authorization::check_workspace_with_caller(
            &ctx,
            &matches,
            scope,
            caller_recorded.as_ref(),
        ),
        None => authorization::check_with_caller(&ctx, &matches, caller_recorded.as_ref()),
    };
    match admission {
        Ok(()) => {}
        Err(error)
            if command_spec.strict_inspection
                && !error.is::<authorization::PermissionRefused>() =>
        {
            tracing::debug!(event = "inspection_caller_undetermined", %error);
        }
        Err(error) => {
            if let Some(cmd) = &governed
                && !authorization::is_version_refusal(&error)
            {
                let (outcome, code) = authorization::classify_error(&error);
                RecordContext {
                    ctx: &ctx,
                    matches: &matches,
                    workspace_scope: workspace_scope.as_ref(),
                    caller_session: caller_session.as_ref(),
                    caller_recorded: caller_recorded.as_ref(),
                }
                .record(cmd, outcome, Some(code));
            }
            return report(&error);
        }
    }
    if matches!(&cli.command, Command::Workspace(args) if args.writes()) {
        ctx.home = ctx.home.opened(Opening::Write);
        if let Err(error) = (|| -> anyhow::Result<()> {
            instrukt_core::config::Agents::converge_file(&ctx.home)?;
            instrukt_core::config::Configuration::load(&ctx.home, None)?;
            init_tracing(&cli.command)
        })() {
            return report(&error);
        }
    }
    if deferred_patch || company_init {
        ctx.home = ctx.home.opened(Opening::Write);
        if !agents_patch && let Err(error) = instrukt_core::config::Agents::converge_file(&ctx.home)
        {
            return report(&error.into());
        }
    }
    // The global layer, which adding a company reads, is brought current as
    // on any writing entry; no project layer is read.
    if company_init && let Err(error) = instrukt_core::config::Configuration::load(&ctx.home, None)
    {
        return report(&error.into());
    }
    let outcome = match cli.command {
        Command::Bugs(args) => bugs::run(args, &mut ctx),
        Command::Status(args) => commands::status::run(&args, &mut ctx, None),
        Command::DevSeed => seed_development(&mut ctx),
        Command::InstallSelf(_) => unreachable!("install-self returns before context admission"),
        Command::Company(args) => company::run(
            args,
            &mut ctx,
            caller_recorded
                .as_ref()
                .and_then(|(assignment, _)| assignment.company.as_ref()),
        ),
        Command::Mcp(args) => mcp::run(
            args,
            &mut ctx,
            instrukt_runner::mcp::Caller {
                session: caller_session.clone(),
                company: caller_recorded
                    .as_ref()
                    .and_then(|(assignment, _)| assignment.company.clone()),
            },
        ),
        Command::Agents(args) => agents::run(args, &mut ctx),
        Command::Secrets(args) => secrets::run(args, &mut ctx),
        Command::Config(args) => config::run(args, &mut ctx),
        Command::Docs(args) => docs::run(args, &mut ctx),
        Command::Workspace(args) => workspace_scope
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("workspace scope was not resolved"))
            .and_then(|scope| workspace::run(args, scope, &mut ctx)),
        Command::Sync(args) => sync::run(args, &mut ctx),
        Command::Init(args) => repository::run_init(args, &mut ctx),
        Command::Hooks(args) => repository::run_hooks(args, &mut ctx),
        Command::Repo(args) => repository::run_repo(args, &mut ctx),
        Command::Specs(args) => specs::run(args, &mut ctx),
        Command::Blueprint(args) => blueprint::run(args, &mut ctx),
        Command::Todo(args) => todo::run(args, &mut ctx),
        Command::Eval(args) => eval::run(args, &mut ctx),
        Command::Review(args) => review::run(args, &mut ctx),
        Command::Events(args) => events::run(
            args,
            &mut ctx,
            instrukt_runner::events::SignalCaller {
                session: caller_session.as_ref(),
                recorded: caller_recorded.as_ref(),
            },
        ),
        Command::History(args) => history::run(args, &mut ctx),
        Command::Webhooks(args) => webhooks::run(args, &mut ctx),
        Command::Ingress(args) => ingress::run(args, &mut ctx),
        Command::Run(args) => runner::run_run(args, &mut ctx),
        Command::Tick(args) => runner::run_tick(args, &mut ctx),
        Command::Ticks(args) => runner::run_ticks(args, &mut ctx),
        Command::Fleet(args) => fleet::run(args, &mut ctx),
        Command::Sessions(args) => runner::run_sessions(
            args,
            &mut ctx,
            caller_session.as_ref(),
            caller_recorded.as_ref().map(|(_, caps)| caps),
        ),
        Command::Install(args) => runner::run_install(args, &mut ctx),
        Command::Backup(args) => backup::run(args, &mut ctx),
        Command::IsSafe(args) => is_safe::run(args, &mut ctx),
        Command::Feedback(args) => feedback::run(args, &mut ctx),
        Command::Jail(args) => jail::run(args, &mut ctx),
        Command::Helpdesk(args) => helpdesk::run(args, &mut ctx),
    };
    let result = outcome.and_then(|code| ctx.out.flush().map(|()| code));
    if !ctx.meter.is_empty()
        && !instrukt_core::fsx::fence_refused()
        && (ctx.home.opening() == Opening::Write || ctx.home.state_db_file().exists())
    {
        instrukt_runner::outside_calls::record_handover(
            &ctx.home,
            ctx.meter.drain(),
            ctx.clock.now(),
        );
    }
    match result {
        Ok(code) => {
            if let Some(cmd) = &governed {
                let (act_outcome, act_code) = if code == ExitCode::SUCCESS {
                    (instrukt_todos::activity::ActionOutcome::Completed, None)
                } else {
                    (
                        instrukt_todos::activity::ActionOutcome::Failed,
                        Some(instrukt_todos::activity::OutcomeCode::Unknown),
                    )
                };
                RecordContext {
                    ctx: &ctx,
                    matches: &matches,
                    workspace_scope: workspace_scope.as_ref(),
                    caller_session: caller_session.as_ref(),
                    caller_recorded: caller_recorded.as_ref(),
                }
                .record(cmd, act_outcome, act_code);
            }
            code
        }
        Err(err) => {
            if let Err(flush_err) = ctx.out.flush() {
                tracing::debug!(event = "stdout_flush_before_error_failed", error = %flush_err);
            }
            if let Some(cmd) = &governed
                && !authorization::is_version_refusal(&err)
            {
                let (act_outcome, act_code) = authorization::classify_error(&err);
                RecordContext {
                    ctx: &ctx,
                    matches: &matches,
                    workspace_scope: workspace_scope.as_ref(),
                    caller_session: caller_session.as_ref(),
                    caller_recorded: caller_recorded.as_ref(),
                }
                .record(cmd, act_outcome, Some(act_code));
            }
            report(&err)
        }
    }
}

struct RecordContext<'a> {
    ctx: &'a Ctx,
    matches: &'a clap::ArgMatches,
    workspace_scope: Option<&'a instrukt_core::workspace::Scope>,
    caller_session: Option<&'a instrukt_core::ids::SessionRef>,
    caller_recorded: Option<&'a authorization::Recorded>,
}

impl RecordContext<'_> {
    fn record(
        &self,
        cmd: &authorization::GovernedCommand,
        outcome: instrukt_todos::activity::ActionOutcome,
        code: Option<instrukt_todos::activity::OutcomeCode>,
    ) {
        // If an earlier write in this invocation already hit the write fence,
        // the process is aborting with `FENCE_EXIT` and must attempt no further writes.
        if instrukt_core::fsx::fence_refused() {
            return;
        }
        let machine_id = instrukt_core::machine::existing_machine_id(&self.ctx.home)
            .ok()
            .flatten()
            .map(|id| id.to_string())
            .unwrap_or_else(|| "unknown".into());
        let eval_fingerprint = instrukt_core::publication::EvalFingerprint::current(&self.ctx.home)
            .ok()
            .flatten()
            .map(|fp| fp.fingerprint);
        let scope = authorization::resolve_entry_scope(
            self.ctx,
            self.matches,
            self.workspace_scope,
            self.caller_recorded,
        );
        let role = self
            .caller_recorded
            .map(|(assignment, _)| assignment.role.to_string());
        let entry = instrukt_todos::activity::GovernedEntry {
            occurred_at: self.ctx.clock.now(),
            machine_id,
            session_id: self.caller_session.map(ToString::to_string),
            role,
            human_involved: cmd.human_involved,
            scope,
            eval_fingerprint,
            action: cmd.action,
            subject: self
                .ctx
                .activity_subject
                .clone()
                .or_else(|| cmd.subject.clone()),
            outcome,
            code,
            result_ref: self.ctx.activity_ref.clone(),
        };
        instrukt_todos::activity::record_best_effort(&self.ctx.home, entry);
    }
}

/// Records an error, prints it to stderr as one line and returns the generic
/// failure status. A machine configuration that cannot be loaded, wherever a
/// command met it, is named as such.
fn report(err: &anyhow::Error) -> ExitCode {
    let line = err
        .chain()
        .find_map(|cause| cause.downcast_ref::<instrukt_core::config::ConfigError>())
        .and_then(machine_layer_line)
        .unwrap_or_else(|| output::error_line(err));
    tracing::error!(event = "command_failed", error = %line);
    eprintln!("instrukt: {line}");
    ExitCode::FAILURE
}

/// The line for `error` when it says the machine layer cannot be loaded.
fn machine_layer_line(error: &instrukt_core::config::ConfigError) -> Option<String> {
    let (path, reason) = error.unloadable_reason()?;
    let home = instrukt_core::home::Home::from_env().ok()?;
    (path == home.global_config()).then(|| {
        format!(
            "the machine configuration {} cannot be read: {reason}; run `instrukt config validate --global` to see what to fix",
            path.display()
        )
    })
}

/// The failure status when the machine layer cannot be loaded, after its one
/// line: the file's own problem for `config validate --global`, which is
/// how it is found; for every other command, the line naming that door.
fn unloadable_machine_layer(matches: &clap::ArgMatches) -> Option<ExitCode> {
    let home = match instrukt_core::home::Home::from_env() {
        Ok(home) => home,
        Err(error) => return Some(report(&error.into())),
    };
    let error = instrukt_core::config::unloadable_machine_layer(&home)?;
    let validating = matches.subcommand().is_some_and(|(name, config)| {
        name == "config"
            && config
                .subcommand()
                .is_some_and(|(name, args)| name == "validate" && args.get_flag("global"))
    });
    let line = if validating {
        output::error_line(&error.into())
    } else {
        machine_layer_line(&error).unwrap_or_else(|| error.to_string())
    };
    tracing::error!(event = "command_failed", error = %line);
    eprintln!("instrukt: {line}");
    Some(ExitCode::FAILURE)
}

/// Select the command source at the composition root.
fn init_tracing(command: &Command) -> anyhow::Result<()> {
    let source = match command {
        Command::DevSeed => "dev-seed",
        Command::InstallSelf(_) => "install-self",
        Command::Status(_) => "status",
        Command::Bugs(_) => "bugs",
        Command::Company(_) => "company",
        Command::Mcp(_) => "mcp",
        Command::Agents(_) => "agents",
        Command::Secrets(_) => "secrets",
        Command::Config(_) => "config",
        Command::Docs(_) => "docs",
        Command::Workspace(_) => "workspace",
        Command::Sync(_) => "sync",
        Command::Init(_) => "init",
        Command::Hooks(_) => "hooks",
        Command::Repo(_) => "repo",
        Command::Specs(_) => "specs",
        Command::Blueprint(_) => "blueprint",
        Command::Todo(_) => "todo",
        Command::Eval(_) => "eval",
        Command::Review(_) => "review",
        Command::Events(_) => "events",
        Command::History(_) => "history",
        Command::Webhooks(_) => "webhooks",
        Command::Ingress(_) => "ingress",
        Command::Run(_) => "run",
        Command::Tick(_) => "tick",
        Command::Ticks(_) => "ticks",
        Command::Fleet(_) => "fleet",
        Command::Sessions(_) => "sessions",
        Command::Install(_) => "install",
        Command::Backup(_) => "backup",
        Command::IsSafe(_) => "is-safe",
        Command::Feedback(_) => "feedback",
        Command::Jail(_) => "jail",
        Command::Helpdesk(_) => "helpdesk",
    };
    diagnostics::init(
        source,
        matches!(
            command,
            Command::Mcp(_) | Command::Backup(_) | Command::IsSafe(_) | Command::Feedback(_)
        ),
    )
}

fn seed_development(ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    use instrukt_core::{config, publication};
    if !ctx.home.is_development() {
        anyhow::bail!("dev-seed requires the repository development wrapper");
    }
    config::init(&ctx.home, &config::Layer::Global, None)?;
    config::Agents::load(&ctx.home)?;
    let report = publication::sync(&publication::SyncRequest {
        home: &ctx.home,
        cwd: &ctx.cwd,
        wiring: &instrukt_core::interfaces::CoreWiring::default(),
        now: ctx.clock.now(),
    })?;
    if let publication::SyncOutcome::Refused { refusal, .. } = report.outcome {
        anyhow::bail!("development publication refused: {refusal}");
    }
    instrukt_core::fsx::atomic_write(&ctx.home.root().join(".seeded-v1"), b"1\n")?;
    Ok(ExitCode::SUCCESS)
}

fn run_install_self(args: &InstallSelfArgs) -> ExitCode {
    let home = match instrukt_core::home::Home::from_env() {
        Ok(home) => home,
        Err(error) => {
            eprintln!("instrukt: {error}");
            return ExitCode::FAILURE;
        }
    };
    match instrukt_runner::self_update::install_self_executable(&home, &args.destination) {
        Ok(outcome) => {
            if let Some(signing) = outcome.signing {
                let mut out = output::Output::stdout();
                if let Err(err) = out.line(&signing.summary_line()).and_then(|()| out.flush()) {
                    eprintln!("instrukt: {err}");
                    return ExitCode::FAILURE;
                }
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("instrukt: {error}");
            ExitCode::FAILURE
        }
    }
}
