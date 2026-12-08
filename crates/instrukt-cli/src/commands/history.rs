//! Command composition for the runner's retained history.
use crate::context::Ctx;
use instrukt_runner::history;
use std::{process::ExitCode, time::Duration};

#[derive(Debug, clap::Args)]
pub struct HistoryArgs {
    #[command(subcommand)]
    command: Command,
}
#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Extract cold conversation history synchronously under the history lock.
    Extract {
        #[arg(long)]
        json: bool,
    },
    #[command(hide = true)]
    Maintain,
    /// Search locally and on explicitly participating cluster computer ids.
    Search {
        query: String,
        #[arg(long,default_value_t=50,value_parser=clap::value_parser!(u16).range(1..=1000))]
        limit: u16,
        #[arg(long = "computer")]
        computers: Vec<String>,
        /// Read hosted company stores serially from the operator home.
        #[arg(long, conflicts_with = "computers")]
        hosted_companies: bool,
        /// Total hosted-inspection or remote-reply budget in seconds.
        #[arg(long,default_value_t=10,value_parser=clap::value_parser!(u16).range(1..=120))]
        timeout: u16,
        #[arg(long)]
        json: bool,
    },
    /// Read a retained conversation's document by conversation id or legacy alias: a runtime conversation's thread and messages, or the document its import retained.
    Show {
        source: String,
        conversation: String,
    },
}
pub fn run(args: HistoryArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let enabled = if matches!(args.command, Command::Maintain) {
        instrukt_core::config::Configuration::load_global(&ctx.home)?;
        history::enabled(&ctx.home)?
    } else {
        instrukt_core::config::Configuration::load_at(&ctx.home, &ctx.cwd)?
            .module_enabled(instrukt_core::config::Module::History)?
    };
    anyhow::ensure!(
        enabled,
        "the history module is off; switch it on with `modules.history: true` in instrukt.yaml"
    );
    execute(args, ctx).map_err(|error| {
        tracing::error!(event="history_command_failed",error=%format!("{error:#}"));
        let detail = error.downcast_ref::<history::HistoryError>().map_or_else(
            || "history operation failed; inspect this computer's history logs".into(),
            history::HistoryError::public_message,
        );
        anyhow::anyhow!(detail)
    })
}
fn execute(args: HistoryArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    match args.command {
        Command::Extract { json } => {
            ctx.turn_writing()?;
            let env = crate::wiring::environment(ctx)?;
            let sources = history::Sources {
                runtimes: crate::runtimes::registry(),
                company: crate::wiring::company(&ctx.meter),
            };
            let report = history::extract(&ctx.home, &env, &sources, ctx.clock.now())?;
            if json {
                ctx.out.json(&report)?;
            } else {
                ctx.out.line(&format!(
                    "extraction completed: loaded {} conversations",
                    report.loaded
                ))?;
            }
        }
        Command::Maintain => {
            ctx.turn_writing_global()?;
            let env = crate::wiring::environment(ctx)?;
            let sources = history::Sources {
                runtimes: crate::runtimes::registry(),
                company: crate::wiring::company(&ctx.meter),
            };
            while history::maintain(&ctx.home, &env, &sources, ctx.clock.now())?
                == history::Maintenance::Pending
            {}
        }
        Command::Search {
            query,
            limit,
            computers,
            hosted_companies,
            timeout,
            json,
        } => {
            let result = history::search(
                &ctx.home,
                crate::wiring::company(&ctx.meter).as_ref(),
                &history::Search {
                    query: &query,
                    limit: usize::from(limit),
                    computers: &computers,
                    hosted_companies,
                    timeout: Duration::from_secs(u64::from(timeout)),
                },
            )?;
            if json {
                ctx.out.json(&result)?;
            } else {
                for found in &result.matches {
                    let company = found
                        .company
                        .as_ref()
                        .map(|company| format!("company {company} | "))
                        .unwrap_or_default();
                    ctx.out.line(&format!(
                        "{company}{} (origin {}) | {} | {} | {}\n{}",
                        found.store_computer,
                        found.computer,
                        found.source,
                        found.conversation,
                        found.title,
                        found.excerpt
                    ))?;
                }
                for failure in &result.failures {
                    let company = failure
                        .company
                        .as_ref()
                        .map(|company| format!("company {company} | "))
                        .unwrap_or_default();
                    ctx.out.line(&format!(
                        "{company}incomplete: {} | {} | {}",
                        failure.computer, failure.operation, failure.detail
                    ))?;
                }
            }
            if !result.failures.is_empty() {
                return Ok(crate::output::could_not(&format!(
                    "the search is incomplete: {} could not be searched; each is named {}",
                    match result.failures.len() {
                        1 => "1 history source".to_owned(),
                        n => format!("{n} history sources"),
                    },
                    if json {
                        "in the output's `failures`"
                    } else {
                        "on an `incomplete:` line"
                    }
                )));
            }
        }
        Command::Show {
            source,
            conversation,
        } => ctx
            .out
            .json(&history::show(&ctx.home, &source, &conversation)?)?,
    }
    Ok(ExitCode::SUCCESS)
}

/// A private, finite maintenance process can outlive this caller's bounded wait.
/// Like the existing hook worker, it inherits application roots and gets its own
/// process group. A reaper waits if this short-lived parent remains running.
pub(super) fn arrange(ctx: &Ctx) -> anyhow::Result<()> {
    if !history::enabled(&ctx.home)? {
        return Ok(());
    }
    super::runner::start_maintenance(ctx, &["history", "maintain"], "history")
}
