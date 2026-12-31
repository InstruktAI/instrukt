//! Runner commands: `run`, `tick`, `ticks status`, `sessions …`, `install`.
use std::process::ExitCode;
use std::time::Duration;

use anyhow::bail;
use instrukt_runner::sessions::Sessions;
use instrukt_runner::{
    installation::{CommandDemand, InstallScope},
    runner::{Command, TickOutcome},
};

use crate::wiring::with_installation;

use crate::context::Ctx;
use crate::wiring;

#[derive(Debug, clap::Args)]
pub struct RunArgs {
    /// Run as instrukt's owned runner service: wait for a run started by
    /// hand instead of failing. The service definition passes it.
    #[arg(long, hide = true)]
    service: bool,
}

/// Runs the runner until stopped: a wake-up every minute, holding the
/// runner lock.
pub fn run_run(args: RunArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    ctx.runtimes = crate::runtimes::runner_registry(&ctx.clock);
    wiring::execute_runner(
        ctx,
        Command::Run {
            service: args.service,
        },
    )?;
    Ok(ExitCode::SUCCESS)
}

#[derive(Debug, clap::Args)]
pub struct TickArgs {
    #[arg(long, hide = true)]
    retention_maintenance: bool,
    #[arg(long, hide = true)]
    activity_capture: bool,
    #[arg(
        long,
        hide = true,
        conflicts_with_all = ["activity_capture", "retention_maintenance"]
    )]
    self_update: bool,
}

/// One wake-up, as the OS scheduler invokes it every minute. Exits at once
/// while `instrukt run` holds the runner lock.
pub fn run_tick(args: TickArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    // `--self-update` is exclusive with the other hidden switches; when
    // activity capture and retention maintenance are combined, capture takes
    // precedence.
    let command = if args.self_update {
        Command::MaintainSelfUpdate
    } else if args.activity_capture {
        Command::CaptureActivity
    } else if args.retention_maintenance {
        Command::MaintainRetention
    } else {
        Command::Tick
    };
    ctx.runtimes = crate::runtimes::runner_registry(&ctx.clock);
    if wiring::execute_runner(ctx, command)? == TickOutcome::Busy {
        ctx.out
            .line("the runner is busy; this wake-up was skipped")?;
    }
    Ok(ExitCode::SUCCESS)
}

#[derive(Debug, clap::Args)]
pub struct TicksArgs {
    #[command(subcommand)]
    command: TicksCommand,
}

#[derive(Debug, clap::Subcommand)]
enum TicksCommand {
    /// Show the last wake-up; warns when none arrived for five minutes.
    Status(JsonArgs),
}

#[derive(Debug, clap::Args)]
struct JsonArgs {
    /// Render as JSON.
    #[arg(long)]
    json: bool,
}

pub fn run_ticks(args: TicksArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    match args.command {
        TicksCommand::Status(args) => {
            let status = with_installation(ctx, true, InstallScope::All, |request| {
                instrukt_runner::installation::ticks_status(request, ctx.clock.now())
            })?;
            if args.json {
                ctx.out.json(&status)?;
            } else {
                ctx.out.line(&format!("registration: {}", status.mode))?;
                match status.last_wakeup {
                    None => ctx.out.line("no wake-up ever recorded")?,
                    Some(last) => ctx.out.line(&format!("last wake-up: {last}"))?,
                }
                if status.stale {
                    ctx.out.line(
                        "warning: no wake-up for more than five minutes; check `instrukt install`",
                    )?;
                }
                for finding in status.registration.findings {
                    ctx.out.line(&format!("unmet: {finding}"))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

#[derive(Debug, clap::Args)]
pub struct SessionsArgs {
    #[command(subcommand)]
    command: SessionsCommand,
}

#[derive(Debug, clap::Subcommand)]
enum SessionsCommand {
    /// List this project's active and settled runtime threads, newest activity first.
    List(ListArgs),
}

#[derive(Debug, clap::Args)]
struct ListArgs {
    /// Settled-thread window (default 3d), e.g. 24h or 30m. Active threads always show.
    #[arg(long,value_parser=parse_since,conflicts_with="all")]
    since: Option<Duration>,
    /// Include all settled threads as well as all active threads.
    #[arg(long)]
    all: bool,
    #[arg(long)]
    json: bool,
}

fn parse_since(text: &str) -> Result<Duration, String> {
    let at = text
        .find(|c: char| !c.is_ascii_digit())
        .ok_or_else(|| "duration needs a unit: s, m, h, d or w".to_owned())?;
    let (number, unit) = text.split_at(at);
    let number = number
        .parse::<u64>()
        .map_err(|_| "duration needs a nonnegative integer".to_owned())?;
    let scale = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        "w" => 604800,
        _ => return Err("duration unit must be s, m, h, d or w".into()),
    };
    number
        .checked_mul(scale)
        .map(Duration::from_secs)
        .ok_or_else(|| "duration is too large".into())
}

pub fn run_sessions(
    args: SessionsArgs,
    ctx: &mut Ctx,
    caller: Option<&instrukt_core::ids::SessionRef>,
    capabilities: Option<&instrukt_core::capabilities::Capabilities>,
) -> anyhow::Result<ExitCode> {
    let config =
        CommandDemand::Sessions.require(&ctx.home, ctx.root()?.as_deref(), |generation| {
            wiring::company(&ctx.meter).demand(generation)
        })?;
    let env = wiring::environment(ctx)?;
    let runtimes = crate::runtimes::registry();
    let sessions = Sessions::new(&ctx.home, &config, &env, &runtimes);
    match args.command {
        SessionsCommand::List(args) => {
            let since = if args.all {
                None
            } else {
                Some(args.since.unwrap_or(Duration::from_secs(3 * 86400)))
            };
            let threads = sessions.list(&ctx.cwd, since, ctx.clock.now(), caller, capabilities)?;
            if args.json {
                ctx.out.json(&threads)?;
            } else {
                for thread in threads {
                    ctx.out.line(&format!(
                        "{} | {} | {} | {}",
                        thread.session,
                        thread.title.as_deref().unwrap_or("untitled"),
                        thread.state,
                        thread
                            .last_activity
                            .map(|t| t.to_string())
                            .unwrap_or_else(|| "unknown".into())
                    ))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

#[derive(Debug, clap::Args)]
#[command(
    after_help = "Scheduler locations: SYSTEMD_UNIT_PATH selects the native systemd search path (the running manager must include the first explicit absolute directory). INSTRUKT_LAUNCH_AGENTS_DIR selects an absolute plist directory, default ~/Library/LaunchAgents; alternate directories are loaded explicitly and are not login-scanned automatically. INSTRUKT_CRONTAB_FILE selects an absolute file-only table, never account registration; unset uses the executing user's native crontab."
)]
pub struct InstallArgs {
    /// Compare desired and actual infrastructure, and report pending upgrades, without changing packages, services or data; nonzero while anything is unmet or pending.
    #[arg(long)]
    check: bool,
    /// Limit convergence to one scope's dependencies (`conversations` converges the runner service and, on macOS, the local speech-to-text server). Full demand still protects shared resources and leaves the global home backup timer untouched.
    #[arg(long, value_parser = ["todos", "events", "history", "conversations"])]
    module: Option<String>,
    /// Render per-resource results and findings as JSON.
    #[arg(long)]
    json: bool,
    /// Internal in-service self-update convergence flag: never unloads the
    /// active runner service mid-convergence.
    #[arg(long, hide = true)]
    self_update_from_service: bool,
}

/// Converge infrastructure demanded by adopted projects; modules off withdraw
/// only unneeded owned units. Resolve reported prerequisites and rerun this command.
pub fn run_install(args: InstallArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let scope = match args.module.as_deref() {
        None => InstallScope::All,
        Some("todos") => InstallScope::Todos,
        Some("events") => InstallScope::Events,
        Some("history") => InstallScope::History,
        Some("conversations") => InstallScope::Conversations,
        Some(other) => bail!("unknown install scope `{other}`"),
    };
    let report = wiring::install(ctx, scope, args.check, args.self_update_from_service)?;
    let healthy = report.healthy();
    if args.json {
        ctx.out.json(&report)?;
    } else {
        for notice in &report.notices {
            ctx.out.line(&format!("notice: {notice}"))?;
        }
        if report.resources.is_empty() && report.findings.is_empty() {
            ctx.out
                .line("no enabled adopted project demands background infrastructure")?;
        }
        for resource in report.resources {
            ctx.out.line(&format!(
                "{}: {} | {} | projects: {} | {}",
                resource.disposition,
                resource.name,
                resource
                    .paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                resource.projects.join(", "),
                resource.detail
            ))?;
        }
        for finding in report.findings {
            ctx.out.line(&format!("unmet: {finding}"))?;
        }
    }
    if healthy {
        Ok(ExitCode::SUCCESS)
    } else if args.check {
        Ok(ExitCode::FAILURE)
    } else {
        ctx.out.could_not(if args.json {
            "the installation is incomplete; resolve each entry of the output's `findings` and run `instrukt install` again"
        } else {
            "the installation is incomplete; resolve each `unmet:` line above and run `instrukt install` again"
        })
    }
}
