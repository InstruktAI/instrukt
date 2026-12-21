//! Public help-desk operations, GDPR right-of-access export, right-to-erasure,
//! human hand-over replies (with verified-email fallback), and AI resume over
//! the dedicated help-desk store `state/helpdesk.db`
//! (`project/instrukt/spec/feature/company/visitor-assistance`,
//! `project/instrukt/spec/feature/runner/procedure-isolation`,
//! `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`).

use std::io::Read as _;
use std::process::ExitCode;

use instrukt_company::conversations::{
    HelpdeskReplyRequest, HelpdeskReplyTransport, send_helpdesk_reply,
};
use instrukt_core::config::Configuration;
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::jailed::{
    HelpdeskStore, JailedRuntime, list_channels, resume_automated_handling,
};

use crate::context::Ctx;
use crate::wiring;

#[derive(Debug, clap::Args)]
pub struct HelpdeskArgs {
    #[command(subcommand)]
    command: HelpdeskCommand,
}

#[derive(Debug, clap::Subcommand)]
enum HelpdeskCommand {
    /// List visitor help-desk channels for a company from `state/helpdesk.db`.
    List {
        #[arg(long)]
        company: ProjectSlug,
        #[arg(long)]
        json: bool,
    },
    /// Send a human reply back to a visitor help-desk channel (falling back to
    /// the visitor's active verified email when the channel is closed or past
    /// its reply window; never emailing an unverified address).
    Reply {
        #[arg(long)]
        company: ProjectSlug,
        #[arg(long, value_name = "CHANNEL_REF")]
        channel: String,
        /// Reply body. Pass `-` to read from stdin.
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        text: String,
        #[arg(long)]
        json: bool,
    },
    /// Explicitly resume automated jailed AI handling for a handed-over
    /// verified visitor channel.
    Resume {
        #[arg(long)]
        company: ProjectSlug,
        #[arg(long, value_name = "CHANNEL_REF")]
        channel: String,
        #[arg(long)]
        json: bool,
    },
    /// Export all help-desk conversations, turns, audited tool steps, channel
    /// links, and daily usage for one company and email address from
    /// `state/helpdesk.db` (GDPR Art. 15).
    Export {
        #[arg(long)]
        company: ProjectSlug,
        #[arg(long)]
        email: String,
        #[arg(long)]
        json: bool,
    },
    /// Atomically erase all help-desk records for one company and email address
    /// (or one opaque `--channel` reference, including never-verified visitors)
    /// from `state/helpdesk.db` and reclaim freelist/WAL pages without touching
    /// `state/instrukt.db` (GDPR Art. 17).
    Erase {
        #[arg(long)]
        company: ProjectSlug,
        #[arg(long, conflicts_with = "channel", required_unless_present = "channel")]
        email: Option<String>,
        #[arg(
            long,
            value_name = "CHANNEL_REF",
            conflicts_with = "email",
            required_unless_present = "email"
        )]
        channel: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

fn read_text(raw: String) -> anyhow::Result<String> {
    if raw == "-" {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        Ok(buf)
    } else {
        Ok(raw)
    }
}

pub fn run(args: HelpdeskArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let env = wiring::environment(ctx)?;
    let now = ctx.clock.now();
    match args.command {
        HelpdeskCommand::List { company, json } => {
            let store = HelpdeskStore::new(&ctx.home);
            let channels = list_channels(&store, &company)?;
            if json {
                ctx.out.json(&channels)?;
            } else if channels.is_empty() {
                ctx.out.line(&format!(
                    "no visitor help-desk channels recorded for company {company}"
                ))?;
            } else {
                for ch in &channels {
                    let who = ch.verified_email.as_deref().unwrap_or("unverified");
                    ctx.out.line(&format!(
                        "{}  connector={}  state={}  visitor={}  updated={}",
                        ch.channel_ref,
                        ch.connector,
                        ch.state.as_str(),
                        who,
                        ch.updated_at,
                    ))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        HelpdeskCommand::Reply {
            company,
            channel,
            text,
            json,
        } => {
            let body = read_text(text)?;
            let builders = crate::connectors::builders();
            let env_lookup = |name: &str| env.get(name).map(str::to_owned);
            let receipt = send_helpdesk_reply(HelpdeskReplyRequest {
                home: &ctx.home,
                company: &company,
                channel_ref: &channel,
                text: &body,
                builders: &builders,
                env_lookup: &env_lookup,
                meter: &ctx.meter,
                now,
                extra_smtp_root_ca_der: None,
            })?;
            if json {
                ctx.out.json(&receipt)?;
            } else {
                let via = match receipt.transport {
                    HelpdeskReplyTransport::Channel => "channel",
                    HelpdeskReplyTransport::EmailFallback => "verified email fallback",
                };
                ctx.out.line(&format!(
                    "delivered reply to {} in company {} via {} ({} piece(s))",
                    receipt.channel_ref, receipt.company, via, receipt.pieces
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        HelpdeskCommand::Resume {
            company,
            channel,
            json,
        } => {
            let cfg = Configuration::load_company(&ctx.home, &company)?;
            let helpdesk_cfg = cfg.helpdesk()?;
            let store = HelpdeskStore::new(&ctx.home);
            let updated = match resume_automated_handling(
                &store,
                &company,
                &channel,
                helpdesk_cfg.retention,
                now,
            )? {
                Ok(ch) => ch,
                Err(reason) => anyhow::bail!("{reason}"),
            };
            if json {
                ctx.out.json(&updated)?;
            } else {
                ctx.out.line(&format!(
                    "resumed automated help-desk handling for {} in company {}",
                    updated.channel_ref, updated.company
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        HelpdeskCommand::Export {
            company,
            email,
            json,
        } => {
            let runtime = JailedRuntime::new(ctx.home.clone(), env).with_meter(ctx.meter.clone());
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
            channel,
            json,
        } => {
            let runtime = JailedRuntime::new(ctx.home.clone(), env).with_meter(ctx.meter.clone());
            let report = match (email, channel) {
                (Some(addr), None) => runtime.erase_by_email(&company, &addr)?,
                (None, Some(cref)) => runtime.erase_by_channel(&company, &cref)?,
                _ => anyhow::bail!("provide either `--email` or `--channel`"),
            };
            if json {
                ctx.out.json(&report)?;
            } else {
                let target = if report.email.is_empty() {
                    "channel".to_owned()
                } else {
                    report.email.clone()
                };
                ctx.out.line(&format!(
                    "erased {} conversation(s), {} turn(s), {} step(s), {} channel(s), {} website conversation(s), {} website message(s), {} processed message marker(s) for {} in company {} (vacuumed={})",
                    report.conversations_deleted,
                    report.turns_deleted,
                    report.steps_deleted,
                    report.channels_deleted,
                    report.website_conversations_deleted,
                    report.website_messages_deleted,
                    report.processed_messages_deleted,
                    target,
                    report.company,
                    report.vacuumed,
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
