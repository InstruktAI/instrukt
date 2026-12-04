//! `instrukt company reply|status|targets|message`: explicit frontstage reply
//! outbox, active-turn progress updates, reachable target discovery, and direct
//! outreach for company conversation sessions.
use std::io::Read as _;
use std::process::ExitCode;

use crate::{context::Ctx, wiring};
use instrukt_company::conversations::{
    list_targets, queue_explicit_reply, queue_outreach, set_turn_status,
};
use instrukt_core::config::Configuration;

#[derive(Debug, clap::Args)]
pub struct CompanyArgs {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Queue an explicit reply to a company conversation through the durable
    /// explicit reply outbox.
    Reply {
        /// Provider conversation ID to reply to. Optional when the connector
        /// uses `session_scope: conversation` (defaults to the bound
        /// conversation); required under `session_scope: company`.
        #[arg(long, value_name = "CONVERSATION")]
        conversation: Option<String>,
        /// Reply body. Pass `-` to read the reply from stdin.
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        text: String,
        /// Emit the queued reply summary as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Publish a short curated progress update for the active addressed turn.
    Status {
        /// Provider conversation ID. Optional when the connector uses
        /// `session_scope: conversation`; required under `session_scope: company`
        /// and must match the currently active addressed turn's conversation.
        #[arg(long, value_name = "CONVERSATION")]
        conversation: Option<String>,
        /// Single-line curated status text (at most 256 UTF-8 bytes).
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        text: String,
        /// Emit the updated status summary as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List reachable channels and full workspace members for the active
    /// company conversation session's connector.
    Targets {
        /// Emit the reachable channels and members as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Queue a direct outreach message to a workspace member (`<email>`),
    /// reachable channel (`#<channel>`), or raw conversation ID within the
    /// calling session's bound company and connector.
    Message {
        /// Destination address: canonical member email, `#channel`, or raw
        /// conversation ID.
        #[arg(long, value_name = "TARGET")]
        to: String,
        /// Outreach message body. Pass `-` to read the message from stdin.
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        text: String,
        /// Emit the queued outreach summary as JSON.
        #[arg(long)]
        json: bool,
    },
}

fn read_text_arg(text: String) -> anyhow::Result<String> {
    if text == "-" {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        Ok(buf)
    } else {
        Ok(text)
    }
}

pub fn run(args: CompanyArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let env = wiring::environment(ctx)?;
    let config = Configuration::load_global(&ctx.home)?;
    let runtime = config.runner_runtime()?;
    let session = config.caller(&env)?;
    match args.command {
        Command::Reply {
            conversation,
            text,
            json,
        } => {
            let Some(session) = session else {
                anyhow::bail!(
                    "`instrukt company reply` requires a recognized active company conversation session"
                );
            };
            let adapter = crate::runtimes::adapter(runtime.name(), &env)?;
            let body = read_text_arg(text)?;
            let queued = queue_explicit_reply(
                &ctx.home,
                &session,
                adapter.as_ref(),
                conversation.as_deref(),
                &body,
                ctx.clock.now(),
            )?;
            if json {
                ctx.out.json(&queued)?;
            } else {
                ctx.out.line(&format!(
                    "Queued reply for {} ({}, {} piece(s), turn {}).",
                    queued.conversation, queued.connector, queued.pieces, queued.turn
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Status {
            conversation,
            text,
            json,
        } => {
            let Some(session) = session else {
                anyhow::bail!(
                    "`instrukt company status` requires a recognized active company conversation session"
                );
            };
            let adapter = crate::runtimes::adapter(runtime.name(), &env)?;
            let summary = set_turn_status(
                &ctx.home,
                &session,
                adapter.as_ref(),
                conversation.as_deref(),
                &text,
                ctx.clock.now(),
            )?;
            if json {
                ctx.out.json(&summary)?;
            } else {
                ctx.out.line(&format!(
                    "Updated status for {} ({}): {}",
                    summary.conversation, summary.connector, summary.text
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Targets { json } => {
            let Some(session) = session else {
                anyhow::bail!(
                    "`instrukt company targets` requires a recognized active company conversation session"
                );
            };
            let builders = crate::connectors::builders();
            let targets = list_targets(
                &ctx.home,
                &session,
                &builders,
                &|key| env.get(key).map(str::to_owned),
                ctx.clock.now(),
            )?;
            if json {
                ctx.out.json(&targets)?;
            } else {
                ctx.out.line("Channels:")?;
                if targets.channels.is_empty() {
                    ctx.out.line("  (none)")?;
                } else {
                    for ch in &targets.channels {
                        let visibility = if ch.is_private { "private" } else { "public" };
                        ctx.out
                            .line(&format!("  {} ({visibility}, {})", ch.address, ch.id))?;
                    }
                }
                ctx.out.line("Members:")?;
                if targets.members.is_empty() {
                    ctx.out.line("  (none)")?;
                } else {
                    for m in &targets.members {
                        let email = m
                            .email
                            .as_deref()
                            .map(|e| format!(" <{e}>"))
                            .unwrap_or_default();
                        let admin = if m.is_admin { " (admin)" } else { "" };
                        ctx.out.line(&format!("  {}{email}{admin}", m.name))?;
                    }
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Message { to, text, json } => {
            let Some(session) = session else {
                anyhow::bail!(
                    "`instrukt company message` requires a recognized active company conversation session"
                );
            };
            let body = read_text_arg(text)?;
            let builders = crate::connectors::builders();
            let queued = queue_outreach(
                &ctx.home,
                &session,
                &builders,
                &|key| env.get(key).map(str::to_owned),
                &to,
                &body,
                ctx.clock.now(),
            )?;
            if json {
                ctx.out.json(&queued)?;
            } else {
                ctx.out.line(&format!(
                    "Queued message for {} ({}, {} piece(s), turn {}).",
                    queued.display, queued.connector, queued.pieces, queued.turn
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
