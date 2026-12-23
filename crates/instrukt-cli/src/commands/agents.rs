//! Runtime facts and scoped availability; never edits provider configuration.
use crate::context::Ctx;
use instrukt_runner::agents::{self, Availability, AvailabilityStatus};
use std::process::ExitCode;

#[derive(Debug, clap::Args)]
pub struct AgentsArgs {
    #[command(subcommand)]
    command: AgentCommand,
}
#[derive(Debug, clap::Subcommand)]
enum AgentCommand {
    /// Configured accounts and effective role candidates in fallback order.
    List,
    /// Show normalized local agent/model availability; expired marks lapse.
    Availability,
    /// The account and model to start a role on now, as native delegation
    /// takes them. For a role that checks work, the provider of the model the
    /// calling session runs on comes last.
    Select {
        /// Role to start, such as commit-reviewer.
        role: instrukt_core::ids::RoleName,
    },
    /// Mark an agent profile or one model available, unavailable or degraded.
    Status {
        /// Configured profile name.
        profile: instrukt_core::ids::ProfileName,
        /// New capacity status. Degraded capacity is skipped for automated dispatch.
        #[arg(value_enum)]
        status: Status,
        /// Restrict the mark to this model instead of the entire profile.
        #[arg(long)]
        model: Option<String>,
        /// Absolute RFC3339 expiry; required for non-available model marks.
        #[arg(long)]
        until: Option<jiff::Timestamp>,
        /// Cause of the mark; required when unavailable.
        #[arg(long)]
        reason: Option<String>,
    },
}
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum Status {
    Available,
    Unavailable,
    Degraded,
}
pub fn run(args: AgentsArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let output = match args.command {
        AgentCommand::List => {
            serde_json::to_string_pretty(&instrukt_core::config::Agents::load(&ctx.home)?)?
        }
        AgentCommand::Availability => {
            serde_json::to_string_pretty(&agents::availability(&ctx.home, ctx.clock.now())?)?
        }
        AgentCommand::Select { role } => {
            let env = crate::wiring::environment(ctx)?;
            let config = instrukt_core::config::Configuration::load_at(&ctx.home, &ctx.cwd)?;
            let makers: Vec<_> = config.caller(&env)?.into_iter().collect();
            serde_json::to_string_pretty(&agents::select_native(
                &ctx.home,
                &config,
                &env,
                &ctx.runtimes,
                role.as_str(),
                &makers,
                ctx.clock.now(),
            )?)?
        }
        AgentCommand::Status {
            profile,
            status,
            model,
            until,
            reason,
        } => {
            let mark = Availability {
                profile,
                model,
                status: match status {
                    Status::Available => AvailabilityStatus::Available,
                    Status::Unavailable => AvailabilityStatus::Unavailable,
                    Status::Degraded => AvailabilityStatus::Degraded,
                },
                until,
                reason,
            };
            agents::mark_availability(&ctx.home, &mark, ctx.clock.now())?;
            instrukt_runner::transport::announce(&ctx.home, ctx.clock.now());
            serde_json::to_string_pretty(&agents::availability(&ctx.home, ctx.clock.now())?)?
        }
    };
    ctx.out.line(&output)?;
    Ok(ExitCode::SUCCESS)
}
