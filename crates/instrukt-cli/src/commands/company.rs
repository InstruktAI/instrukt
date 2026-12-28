//! `instrukt company list|reply|status|members|channels|message|react|scheduled`:
//! local company listing for the platform operator, and direct explicit
//! replies, active-turn progress updates, workspace member and reachable
//! channel discovery, direct outreach, requested reactions, and native
//! scheduled chat messages for company conversation sessions.
use std::io::Read as _;
use std::process::ExitCode;

use crate::{context::Ctx, wiring};
use instrukt_company::conversations::{
    CancelScheduledRequest, ExplicitReply, OutreachContext, OutreachRequest, OutreachTarget,
    ReactionRequest, ScheduleOutreachRequest, cancel_scheduled_message, hand_to_administration,
    list_channels, list_members, list_scheduled_messages, place_reaction, schedule_outreach,
    send_explicit_reply, send_outreach, set_turn_status,
};
use instrukt_core::config::{Admitted, Configuration, Env, RuntimeDeclaration, list_companies};
use instrukt_core::ids::{ProjectSlug, SessionRef};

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
        /// Also send the link to this thread to the person whose message you
        /// are answering, in a private message. They must be a workspace
        /// administrator; otherwise nothing is posted.
        #[arg(long)]
        thread_link: bool,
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
    /// Hand what the administrator of this computer typed into this
    /// conversation's thread, during the running turn, to a private thread
    /// that works with the administrator's own access. Prints where that
    /// thread is.
    #[command(hide = true)]
    Administer {
        /// Emit the private thread's address as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List full workspace members for a company connector (defaults to the
    /// active bound conversation's company and connector, or takes explicit
    /// `--company` + `--connector`).
    Members {
        /// Target company slug (optional when bound; required with `--connector`
        /// when unbound).
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Target connector key (optional when bound; required with `--company`
        /// when unbound).
        #[arg(long, value_name = "CONNECTOR")]
        connector: Option<String>,
        /// Emit the workspace members as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List reachable joined channels for a company connector (defaults to the
    /// active bound conversation's company and connector, or takes explicit
    /// `--company` + `--connector`).
    Channels {
        /// Target company slug (optional when bound; required with `--connector`
        /// when unbound).
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Target connector key (optional when bound; required with `--company`
        /// when unbound).
        #[arg(long, value_name = "CONNECTOR")]
        connector: Option<String>,
        /// Emit the reachable channels as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Send a direct outreach message (or schedule one with `--at`) to a
    /// workspace member (`<email>`), reachable channel (`#<channel>`), or raw
    /// conversation ID. Defaults to the bound company and connector, or takes
    /// explicit `--company` + `--connector`.
    Message {
        /// Target company slug (optional when bound; required with `--connector`
        /// when unbound).
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Target connector key (optional when bound; required with `--company`
        /// when unbound).
        #[arg(long, value_name = "CONNECTOR")]
        connector: Option<String>,
        /// Destination address: canonical member email, `#channel`, or raw
        /// conversation ID.
        #[arg(long, value_name = "TARGET")]
        to: String,
        /// Outreach message body. Pass `-` to read the message from stdin.
        #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
        text: String,
        /// Schedule native provider delivery at an explicit-offset future
        /// ISO-8601 timestamp (for example `2026-12-20T09:00:00Z` or
        /// `2026-12-20T09:00:00+01:00`).
        #[arg(long, value_name = "ISO-8601")]
        at: Option<String>,
        /// Ask for the answer: when the person answers, their own assistant
        /// passes the answer on to the conversation that sends this message.
        #[arg(long, conflicts_with = "at")]
        reply_to_me: bool,
        /// Post only when nothing has been written yet in the direct
        /// conversation with this member; refused, and nothing posted, when it
        /// has begun or the connector cannot tell.
        #[arg(long, conflicts_with = "at")]
        first: bool,
        /// Emit the posted or scheduled outreach summary as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Place a reaction on one existing message, when someone asked for it.
    ///
    /// Name the message in one way: with the id its envelope shows
    /// (`message=<id>`), or with the link to it from the messaging app. The
    /// command succeeds only when the provider confirms the reaction, and
    /// says so when it was already there. It is no reply: answer the person
    /// with `instrukt company reply`.
    #[command(group = clap::ArgGroup::new("address").required(true).args(["message", "link"]))]
    React {
        /// Target company slug (optional when bound; required with `--connector`
        /// when unbound).
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Target connector key (optional when bound; required with `--company`
        /// when unbound).
        #[arg(long, value_name = "CONNECTOR")]
        connector: Option<String>,
        /// The message's own id, as its envelope shows it (`message=<id>`).
        #[arg(long, value_name = "ID")]
        message: Option<String>,
        /// The conversation that holds `--message`. Defaults to the
        /// conversation this session is bound to; required under
        /// `session_scope: company` and when unbound.
        #[arg(long, value_name = "CONVERSATION", conflicts_with = "link")]
        conversation: Option<String>,
        /// The messaging app's link to the message.
        #[arg(long, value_name = "URL")]
        link: Option<String>,
        /// The provider's name of another reaction. Defaults to the
        /// connector's check mark.
        #[arg(long, value_name = "NAME")]
        reaction: Option<String>,
        /// Emit the placed reaction as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List or cancel native scheduled chat messages on a company connector.
    Scheduled {
        #[command(subcommand)]
        command: ScheduledCommand,
    },
}

#[derive(Debug, clap::Subcommand)]
enum ScheduledCommand {
    /// List pending native scheduled chat messages on a company connector.
    List {
        /// Target company slug (optional when bound; required with `--connector`
        /// when unbound).
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Target connector key (optional when bound; required with `--company`
        /// when unbound).
        #[arg(long, value_name = "CONNECTOR")]
        connector: Option<String>,
        /// Optional destination filter: canonical member email, `#channel`, or
        /// raw conversation ID.
        #[arg(long, value_name = "TARGET")]
        to: Option<String>,
        /// Emit the scheduled messages as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Cancel a pending native scheduled chat message on a company connector.
    Cancel {
        /// Target company slug (optional when bound; required with `--connector`
        /// when unbound).
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Target connector key (optional when bound; required with `--company`
        /// when unbound).
        #[arg(long, value_name = "CONNECTOR")]
        connector: Option<String>,
        /// Provider scheduled-message identifier (from `company message --at`
        /// or `company scheduled list`).
        #[arg(long, value_name = "ID")]
        id: String,
        /// Optional provider conversation/channel identifier to cancel directly
        /// without scanning the scheduled list.
        #[arg(long, value_name = "CONVERSATION")]
        conversation: Option<String>,
        /// Emit the cancellation summary as JSON.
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

fn optional_session(ctx: &Ctx) -> anyhow::Result<(Env, Option<SessionRef>)> {
    let env = wiring::environment(ctx)?;
    let config = Configuration::load_global(&ctx.home)?;
    let session = config.caller(&env)?;
    Ok((env, session))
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
            thread_link,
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
                thread_link,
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
        Command::Administer { json } => {
            let (env, runtime, session) = active_session(ctx, "administer")?;
            let adapter = crate::runtimes::adapter(runtime.name(), &env)?;
            let admitted = Admitted::load(&ctx.home)?.generation;
            let opened = hand_to_administration(
                &ctx.home,
                &admitted,
                adapter.as_ref(),
                &session,
                ctx.clock.now(),
            )?;
            if json {
                ctx.out.json(&opened)?;
            } else {
                ctx.out.line(&format!(
                    "The private administrative thread has the request: {}",
                    opened.link.unwrap_or_else(|| opened.session.to_string())
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Members {
            company,
            connector,
            json,
        } => {
            let (env, session) = optional_session(ctx)?;
            let builders = crate::connectors::builders();
            let env_lookup = |key: &str| env.get(key).map(str::to_owned);
            let outreach = OutreachContext {
                home: &ctx.home,
                caller: session.as_ref(),
                target: OutreachTarget {
                    company: company.as_ref(),
                    connector: connector.as_deref(),
                },
                builders: &builders,
                env_lookup: &env_lookup,
                meter: &ctx.meter,
                now: ctx.clock.now(),
            };
            let members = list_members(&outreach)?;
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
        Command::Channels {
            company,
            connector,
            json,
        } => {
            let (env, session) = optional_session(ctx)?;
            let builders = crate::connectors::builders();
            let env_lookup = |key: &str| env.get(key).map(str::to_owned);
            let outreach = OutreachContext {
                home: &ctx.home,
                caller: session.as_ref(),
                target: OutreachTarget {
                    company: company.as_ref(),
                    connector: connector.as_deref(),
                },
                builders: &builders,
                env_lookup: &env_lookup,
                meter: &ctx.meter,
                now: ctx.clock.now(),
            };
            let channels = list_channels(&outreach)?;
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
        Command::Message {
            company,
            connector,
            to,
            text,
            at,
            reply_to_me,
            first,
            json,
        } => {
            let (env, session) = optional_session(ctx)?;
            let body = read_text_arg(text)?;
            let builders = crate::connectors::builders();
            let env_lookup = |key: &str| env.get(key).map(str::to_owned);
            let outreach = OutreachContext {
                home: &ctx.home,
                caller: session.as_ref(),
                target: OutreachTarget {
                    company: company.as_ref(),
                    connector: connector.as_deref(),
                },
                builders: &builders,
                env_lookup: &env_lookup,
                meter: &ctx.meter,
                now: ctx.clock.now(),
            };
            if let Some(at) = at {
                let scheduled = schedule_outreach(
                    &outreach,
                    ScheduleOutreachRequest {
                        to: &to,
                        text: &body,
                        at: &at,
                    },
                )?;
                if json {
                    ctx.out.json(&scheduled)?;
                } else {
                    ctx.out.line(&format!(
                        "Scheduled message {} for {} ({}, conversation {}, at {}).",
                        scheduled.id,
                        scheduled.display,
                        scheduled.connector,
                        scheduled.conversation,
                        scheduled.post_at
                    ))?;
                }
            } else {
                let posted = send_outreach(
                    &outreach,
                    OutreachRequest {
                        to: &to,
                        text: &body,
                        reply_to_me,
                        first,
                    },
                )?;
                if json {
                    ctx.out.json(&posted)?;
                } else {
                    ctx.out.line(&format!(
                        "Posted message for {} ({}, {} piece(s), turn {}).",
                        posted.display, posted.connector, posted.pieces, posted.turn
                    ))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::React {
            company,
            connector,
            message,
            conversation,
            link,
            reaction,
            json,
        } => {
            let request = match (&message, &link) {
                (Some(message), None) => ReactionRequest::Message {
                    message,
                    conversation: conversation.as_deref(),
                },
                (None, Some(link)) => ReactionRequest::Link(link),
                _ => anyhow::bail!("name the message with either `--message` or `--link`"),
            };
            let (env, session) = optional_session(ctx)?;
            let builders = crate::connectors::builders();
            let env_lookup = |key: &str| env.get(key).map(str::to_owned);
            let outreach = OutreachContext {
                home: &ctx.home,
                caller: session.as_ref(),
                target: OutreachTarget {
                    company: company.as_ref(),
                    connector: connector.as_deref(),
                },
                builders: &builders,
                env_lookup: &env_lookup,
                meter: &ctx.meter,
                now: ctx.clock.now(),
            };
            let placed = place_reaction(&outreach, request, reaction.as_deref())?;
            if json {
                ctx.out.json(&placed)?;
            } else {
                ctx.out.line(&format!(
                    "Reaction {} {} message {} ({}, conversation {}).",
                    placed.reaction,
                    if placed.already_present {
                        "was already on"
                    } else {
                        "placed on"
                    },
                    placed.message,
                    placed.connector,
                    placed.conversation
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Scheduled { command } => match command {
            ScheduledCommand::List {
                company,
                connector,
                to,
                json,
            } => {
                let (env, session) = optional_session(ctx)?;
                let builders = crate::connectors::builders();
                let env_lookup = |key: &str| env.get(key).map(str::to_owned);
                let outreach = OutreachContext {
                    home: &ctx.home,
                    caller: session.as_ref(),
                    target: OutreachTarget {
                        company: company.as_ref(),
                        connector: connector.as_deref(),
                    },
                    builders: &builders,
                    env_lookup: &env_lookup,
                    meter: &ctx.meter,
                    now: ctx.clock.now(),
                };
                let scheduled = list_scheduled_messages(&outreach, to.as_deref())?;
                if json {
                    ctx.out.json(&scheduled)?;
                } else if scheduled.is_empty() {
                    ctx.out.line("(none)")?;
                } else {
                    for item in &scheduled {
                        let preview = item
                            .text
                            .as_deref()
                            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
                            .unwrap_or_default();
                        if preview.is_empty() {
                            ctx.out.line(&format!(
                                "{}\t{}\t{}",
                                item.id, item.post_at, item.conversation
                            ))?;
                        } else {
                            ctx.out.line(&format!(
                                "{}\t{}\t{}\t{}",
                                item.id, item.post_at, item.conversation, preview
                            ))?;
                        }
                    }
                }
                Ok(ExitCode::SUCCESS)
            }
            ScheduledCommand::Cancel {
                company,
                connector,
                id,
                conversation,
                json,
            } => {
                let (env, session) = optional_session(ctx)?;
                let builders = crate::connectors::builders();
                let env_lookup = |key: &str| env.get(key).map(str::to_owned);
                let outreach = OutreachContext {
                    home: &ctx.home,
                    caller: session.as_ref(),
                    target: OutreachTarget {
                        company: company.as_ref(),
                        connector: connector.as_deref(),
                    },
                    builders: &builders,
                    env_lookup: &env_lookup,
                    meter: &ctx.meter,
                    now: ctx.clock.now(),
                };
                let cancelled = cancel_scheduled_message(
                    &outreach,
                    CancelScheduledRequest {
                        id: &id,
                        conversation: conversation.as_deref(),
                    },
                )?;
                if json {
                    ctx.out.json(&cancelled)?;
                } else {
                    ctx.out.line(&format!(
                        "Cancelled scheduled message {} ({}, conversation {}).",
                        cancelled.id, cancelled.connector, cancelled.conversation
                    ))?;
                }
                Ok(ExitCode::SUCCESS)
            }
        },
    }
}
