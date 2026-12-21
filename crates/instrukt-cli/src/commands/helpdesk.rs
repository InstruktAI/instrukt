//! GDPR right-of-access export and right-to-erasure commands over the
//! dedicated help-desk store `state/helpdesk.db`
//! (`project/instrukt/spec/feature/runner/procedure-isolation`,
//! `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`).

use std::process::ExitCode;

use instrukt_core::ids::ProjectSlug;
use instrukt_runner::jailed::JailedRuntime;

use crate::context::Ctx;
use crate::wiring;

#[derive(Debug, clap::Args)]
pub struct HelpdeskArgs {
    #[command(subcommand)]
    command: HelpdeskCommand,
}

#[derive(Debug, clap::Subcommand)]
enum HelpdeskCommand {
    /// Export all help-desk conversations, turns, and audited tool steps for
    /// one company and email address from `state/helpdesk.db` (GDPR Art. 15).
    Export {
        #[arg(long)]
        company: ProjectSlug,
        #[arg(long)]
        email: String,
        #[arg(long)]
        json: bool,
    },
    /// Atomically erase all help-desk conversations, turns, and audited tool
    /// steps for one company and email address from `state/helpdesk.db` and
    /// reclaim freelist/WAL pages without touching `state/instrukt.db`
    /// (GDPR Art. 17).
    Erase {
        #[arg(long)]
        company: ProjectSlug,
        #[arg(long)]
        email: String,
        #[arg(long)]
        json: bool,
    },
}

pub fn run(args: HelpdeskArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let env = wiring::environment(ctx)?;
    let runtime = JailedRuntime::new(ctx.home.clone(), env).with_meter(ctx.meter.clone());
    match args.command {
        HelpdeskCommand::Export {
            company,
            email,
            json,
        } => {
            let export = runtime.export_by_email(&company, &email)?;
            if json {
                ctx.out.json(&export)?;
            } else {
                ctx.out.line(&serde_json::to_string_pretty(&export)?)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        HelpdeskCommand::Erase {
            company,
            email,
            json,
        } => {
            let report = runtime.erase_by_email(&company, &email)?;
            if json {
                ctx.out.json(&report)?;
            } else {
                ctx.out.line(&format!(
                    "erased {} conversation(s), {} turn(s), {} step(s) for {} in company {} (vacuumed={})",
                    report.conversations_deleted,
                    report.turns_deleted,
                    report.steps_deleted,
                    report.email,
                    report.company,
                    report.vacuumed,
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
