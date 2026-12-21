//! Operational inspection and local visitor execution for jailed procedures
//! (`project/instrukt/spec/feature/runner/procedure-isolation`).
//!
//! Security boundary: `instrukt jail run` operates strictly as an
//! unauthenticated visitor (no customer-impersonation flag) and invokes the
//! exact production `JailedRuntime` coordinator.

use std::io::Read as _;
use std::process::ExitCode;

use instrukt_core::config::DEFAULT_JAILED_IMAGE;
use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_runner::jailed::{
    ConversationId, JailedRuntime, RecordingActivitySink, TurnAdmission, build_jailed_image,
    events_status_json,
};

use crate::context::Ctx;
use crate::wiring;

#[derive(Debug, clap::Args)]
pub struct JailArgs {
    #[command(subcommand)]
    command: JailCommand,
}

#[derive(Debug, clap::Subcommand)]
enum JailCommand {
    /// Inspect open jailed provider failure episodes recorded on this guest.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Inspect the durable guest-side call audit log for one company.
    Audit {
        #[arg(long)]
        company: ProjectSlug,
        #[arg(long)]
        procedure: Option<SnippetId>,
        #[arg(long)]
        json: bool,
    },
    /// Build the pinned jailed Pi Docker image from release-embedded assets.
    BuildImage {
        /// Docker image tag to build (defaults to `instrukt-jailed-pi:1.10.0-2`).
        #[arg(long, default_value = DEFAULT_JAILED_IMAGE)]
        tag: String,
    },
    /// Execute one unauthenticated visitor turn against a jailed procedure,
    /// reading the visitor message from stdin.
    Run {
        #[arg(long)]
        company: ProjectSlug,
        #[arg(long)]
        procedure: SnippetId,
        /// Existing jailed conversation ID to continue; opens a new one when omitted.
        #[arg(long)]
        conversation: Option<String>,
        /// Opaque visitor session identifier (defaults to `cli-visitor`).
        #[arg(long, default_value = "cli-visitor")]
        visitor: String,
        /// Optional idempotency request ID.
        #[arg(long)]
        request_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

pub fn run(args: JailArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    match args.command {
        JailCommand::Status { json } => {
            let value = events_status_json(&ctx.home);
            if json {
                ctx.out.json(&value)?;
            } else {
                ctx.out.line(&serde_json::to_string_pretty(&value)?)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        JailCommand::Audit {
            company,
            procedure,
            json,
        } => {
            let env = wiring::environment(ctx)?;
            let runtime = JailedRuntime::new(ctx.home.clone(), env).with_meter(ctx.meter.clone());
            let records = runtime.audit_log(&company, procedure.as_ref())?;
            if json {
                ctx.out.json(&records)?;
            } else if records.is_empty() {
                ctx.out.line("No jailed proxy calls recorded.")?;
            } else {
                for row in &records {
                    ctx.out.line(&format!(
                        "{} {} {} {}/{} decision={} outcome={}",
                        row.created_at,
                        row.procedure_id,
                        row.provider,
                        row.tool_kind,
                        row.tool_target,
                        row.decision,
                        row.outcome
                    ))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        JailCommand::BuildImage { tag } => {
            build_jailed_image(&tag).map_err(|e| anyhow::anyhow!(e))?;
            ctx.out.line(&format!("built jailed image {tag}"))?;
            Ok(ExitCode::SUCCESS)
        }
        JailCommand::Run {
            company,
            procedure,
            conversation,
            visitor,
            request_id,
            json,
        } => {
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input)?;
            let input = input.trim();
            if input.is_empty() {
                anyhow::bail!("visitor message on stdin must not be empty");
            }
            let env = wiring::environment(ctx)?;
            let runtime = JailedRuntime::new(ctx.home.clone(), env).with_meter(ctx.meter.clone());
            let admission = TurnAdmission::visitor(company, visitor);
            let conv_id = match conversation {
                Some(id) => ConversationId(id),
                None => runtime.open_conversation(&admission, &procedure)?,
            };
            let req_id =
                request_id.unwrap_or_else(|| format!("cli-{}", ctx.clock.now().as_nanosecond()));
            let sink = RecordingActivitySink::new();
            let outcome = runtime.run_turn(&admission, &conv_id, &req_id, input, &sink)?;
            if json {
                ctx.out.json(&serde_json::json!({
                    "outcome": outcome,
                    "activity": sink.snapshot(),
                }))?;
            } else {
                ctx.out.line(&outcome.reply_text)?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
