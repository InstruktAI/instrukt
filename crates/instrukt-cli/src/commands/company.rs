//! `instrukt company list|reply|status|members|channels|message`: local company
//! listing for the platform operator, and direct explicit replies, active-turn
//! progress updates, workspace member and reachable channel discovery, and
//! direct outreach for company conversation sessions.
use std::io::Read as _;
use std::process::ExitCode;

use crate::{context::Ctx, wiring};
use instrukt_company::conversations::{
    ExplicitReply, OutreachRequest, list_channels, list_members, send_explicit_reply,
    send_outreach, set_turn_status,
};
use instrukt_core::config::{Configuration, Env, RuntimeDeclaration, list_companies};
use instrukt_core::ids::SessionRef;

#[derive(Debug, clap::Args)]
pub struct CompanyArgs {
    #[command(subcommand)]
    command: Command,
}

impl CompanyArgs {
    /// Whether this invocation is the side-effect-free `instrukt company list`
    /// inspection.
    pub fn is_list(&self) -> bool {
        matches!(self.command, Command::List { .. })
    }
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// List the companies registered on this computer.
    List {
        /// Emit the listed companies as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Send an explicit reply directly to a company conversation through its
    /// connector.
    Reply {
        /// Provider conversation ID to reply to. Optional when the connector
        /// uses `session_scope: conversation` (defaults to the bound
        /// conversation); required under `session_scope: company`.
        #[arg(long, value_name = "CONVERSATION")]
        conversation: Option<String>,
        /// Reply body. Pass `-` to read the reply from stdin.
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        text: String,
        /// Emit the posted reply summary as JSON.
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
    /// List full workspace members for the active company conversation
    /// session's connector.
    Members {
        /// Emit the workspace members as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List reachable joined channels for the active company conversation
    /// session's connector.
    Channels {
        /// Emit the reachable channels as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Send a direct outreach message to a workspace member (`<email>`),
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
        /// Emit the posted outreach summary as JSON.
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

fn active_session(
    ctx: &Ctx,
    subcommand: &str,
) -> anyhow::Result<(Env, &'static RuntimeDeclaration, SessionRef)> {
    let env = wiring::environment(ctx)?;
    let config = Configuration::load_global(&ctx.home)?;
    let runtime = config.runner_runtime()?;
    let Some(session) = config.caller(&env)? else {
        anyhow::bail!(
            "`instrukt company {subcommand}` requires a recognized active company conversation session"
        );
    };
    Ok((env, runtime, session))
}

pub fn run(args: CompanyArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    match args.command {
        Command::List { json } => {
            let companies = list_companies(&ctx.home)?;
            if json {
                ctx.out.json(&companies)?;
            } else if companies.is_empty() {
                ctx.out.line("(none)")?;
            } else {
                for entry in &companies {
                    ctx.out
                        .line(&format!("{}\t{}", entry.company, entry.home.display()))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Reply {
            conversation,
            text,
            json,
        } => {
            let (env, runtime, session) = active_session(ctx, "reply")?;
            let adapter = crate::runtimes::adapter(runtime.name(), &env)?;
            let builders = crate::connectors::builders();
            let body = read_text_arg(text)?;
            let posted = send_explicit_reply(ExplicitReply {
                home: &ctx.home,
                caller: &session,
                adapter: adapter.as_ref(),
                builders: &builders,
                env_lookup: &|key| env.get(key).map(str::to_owned),
                meter: &ctx.meter,
                requested_conversation: conversation.as_deref(),
                text: &body,
                now: ctx.clock.now(),
            })?;
            if json {
                ctx.out.json(&posted)?;
            } else {
                ctx.out.line(&format!(
                    "Posted reply for {} ({}, {} piece(s), turn {}).",
                    posted.conversation, posted.connector, posted.pieces, posted.turn
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Status {
            conversation,
            text,
            json,
        } => {
            let (env, runtime, session) = active_session(ctx, "status")?;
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
        Command::Members { json } => {
            let (env, _runtime, session) = active_session(ctx, "members")?;
            let builders = crate::connectors::builders();
            let members = list_members(
                &ctx.home,
                &session,
                &builders,
                &|key| env.get(key).map(str::to_owned),
                &ctx.meter,
                ctx.clock.now(),
            )?;
            if json {
                ctx.out.json(&members)?;
            } else if members.is_empty() {
                ctx.out.line("(none)")?;
            } else {
                for m in &members {
                    let email = m
                        .email
                        .as_deref()
                        .map(|e| format!(" <{e}>"))
                        .unwrap_or_default();
                    let admin = if m.is_admin { " (admin)" } else { "" };
                    ctx.out.line(&format!("{}{email}{admin}", m.name))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Channels { json } => {
            let (env, _runtime, session) = active_session(ctx, "channels")?;
            let builders = crate::connectors::builders();
            let channels = list_channels(
                &ctx.home,
                &session,
                &builders,
                &|key| env.get(key).map(str::to_owned),
                &ctx.meter,
                ctx.clock.now(),
            )?;
            if json {
                ctx.out.json(&channels)?;
            } else if channels.is_empty() {
                ctx.out.line("(none)")?;
            } else {
                for ch in &channels {
                    let visibility = if ch.is_private { "private" } else { "public" };
                    ctx.out
                        .line(&format!("{} ({visibility}, {})", ch.address, ch.id))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Message { to, text, json } => {
            let (env, _runtime, session) = active_session(ctx, "message")?;
            let body = read_text_arg(text)?;
            let builders = crate::connectors::builders();
            let posted = send_outreach(
                &ctx.home,
                &session,
                &builders,
                &|key| env.get(key).map(str::to_owned),
                &ctx.meter,
                OutreachRequest {
                    to: &to,
                    text: &body,
                },
                ctx.clock.now(),
            )?;
            if json {
                ctx.out.json(&posted)?;
            } else {
                ctx.out.line(&format!(
                    "Posted message for {} ({}, {} piece(s), turn {}).",
                    posted.display, posted.connector, posted.pieces, posted.turn
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
