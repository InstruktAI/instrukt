//! `instrukt mcp list|list-tools|call|clients|discover|check-ingress|sign-in|sign-out`:
//! an agent reaches the MCP servers its scope declares, each call carrying the
//! login the rules select.
use std::process::ExitCode;

use crate::{context::Ctx, wiring};
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::mcp::{self, Caller, Origin, Visible};
use jiff::Timestamp;

#[derive(Debug, clap::Args)]
pub struct McpArgs {
    /// The local operator, outside any session: see what that company's
    /// sessions see.
    #[arg(long, global = true, value_name = "NAME")]
    company: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Name each server this caller sees, with its purpose and where it is
    /// declared; contacts no server and reads no secret.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Show the tools and their inputs. If prompted, open the sign-in link and repeat.
    ListTools {
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// Call one tool with a JSON object of arguments and print its result as
    /// JSON. If prompted, open the sign-in link and repeat.
    Call {
        name: String,
        tool: String,
        #[arg(long = "json", value_name = "ARGUMENTS", allow_hyphen_values = true)]
        arguments: String,
    },
    /// List global reusable host-level OAuth clients (`mcp_clients.<name>`) with
    /// their non-secret client IDs and stable shared return addresses.
    Clients {
        #[arg(long)]
        json: bool,
    },
    /// Probe a remote MCP server's OAuth/OIDC/EMA metadata live without writing
    /// any configuration or state.
    Discover {
        url: String,
        #[arg(long)]
        json: bool,
    },
    /// Verify local `ingress.url` and cluster NATS endpoint reachability through the real
    /// sign-in return path without inspecting any other computer's configuration.
    CheckIngress {
        #[arg(long)]
        json: bool,
    },
    /// Send a person their own link to sign in to a company server, as a direct
    /// message. The link is never shown here.
    SignIn {
        name: String,
        /// The member to send it to. Omit to send it to whoever is asking.
        #[arg(long, value_name = "EMAIL")]
        to: Option<String>,
        /// Local operator only (outside any session), with --company: the connector to reach them through.
        #[arg(long, requires = "to", value_name = "NAME")]
        connector: Option<String>,
    },
    /// Clear a named machine login or a company speaker's logins and cancel pending sign-in.
    SignOut {
        /// Required in machine scope. Omit only to sign out of all company servers.
        name: Option<String>,
        /// Local operator only (outside any session): email address to sign out.
        #[arg(long)]
        email: Option<String>,
    },
}

pub fn run(args: McpArgs, ctx: &mut Ctx, caller: Caller) -> anyhow::Result<ExitCode> {
    let asked = args
        .company
        .as_deref()
        .map(ProjectSlug::parse)
        .transpose()?;
    let access = mcp::Access {
        home: &ctx.home,
        caller: &caller,
        company: asked.as_ref(),
        meter: &ctx.meter,
        speaker: &|session| wiring::active_speaker(ctx, session),
        sign_in_dm: &|msg| wiring::send_sign_in_dm(ctx, msg),
    };

    match args.command {
        Command::Clients { json } => {
            let clients = if let Some(ref company) = asked {
                mcp::list_company_clients(&ctx.home, company, Timestamp::now())?
            } else {
                mcp::list_host_clients(&ctx.home, Timestamp::now())?
            };
            if json {
                ctx.out.json(&clients)?;
            } else if clients.is_empty() {
                if let Some(ref company) = asked {
                    ctx.out.line(&format!(
                        "No company-declared MCP OAuth client (`sign_in.client`) for company `{company}`."
                    ))?;
                } else {
                    ctx.out
                        .line("No host-level MCP OAuth client is declared.")?;
                }
            } else {
                for client in &clients {
                    let desc = client
                        .description
                        .as_deref()
                        .map(|d| format!(" — {d}"))
                        .unwrap_or_default();
                    let id = client.client_id.as_deref().unwrap_or("(unset)");
                    let ret = client
                        .return_address
                        .as_deref()
                        .unwrap_or("(set ingress.url to form return address)");
                    let iss = if client.issuer.is_empty() {
                        "(pins on first sign-in)"
                    } else {
                        client.issuer.as_str()
                    };
                    ctx.out.line(&format!(
                        "{}: issuer={iss} client_id={id} return_address={ret}{desc}",
                        client.name
                    ))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Discover { url, json } => {
            let report = mcp::discover_metered(&url, Some(&ctx.meter))?;
            if json {
                ctx.out.json(&report)?;
            } else {
                ctx.out.line(&format!("url: {}", report.url))?;
                if let Some(ref resource) = report.resource {
                    ctx.out.line(&format!("resource: {resource}"))?;
                }
                ctx.out.line(&format!(
                    "authorization_servers: {}",
                    if report.authorization_servers.is_empty() {
                        "none".to_owned()
                    } else {
                        report.authorization_servers.join(", ")
                    }
                ))?;
                ctx.out.line(&format!(
                    "issuer: {}",
                    report.issuer.as_deref().unwrap_or("none")
                ))?;
                ctx.out.line(&format!(
                    "scopes_supported: {}",
                    if report.scopes_supported.is_empty() {
                        "none".to_owned()
                    } else {
                        report.scopes_supported.join(", ")
                    }
                ))?;
                ctx.out.line(&format!(
                    "registration_supported: {}",
                    report.registration_supported
                ))?;
                ctx.out.line(&format!(
                    "pkce_s256_supported: {}",
                    report.pkce_s256_supported
                ))?;
                ctx.out.line(&format!(
                    "iss_parameter_supported: {}",
                    report.iss_parameter_supported
                ))?;
                ctx.out
                    .line(&format!("openid_provider: {}", report.openid_provider))?;
                ctx.out.line(&format!(
                    "signed_return_offered: {}",
                    report.signed_return_offered
                ))?;
                ctx.out.line(&format!(
                    "ema_jwt_bearer_supported: {}",
                    report.ema_jwt_bearer_supported
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::CheckIngress { json } => {
            let report = mcp::check_ingress(&ctx.home)?;
            if json {
                ctx.out.json(&report)?;
            } else {
                ctx.out.line(&format!(
                    "ingress reachable: {} (cluster NATS endpoint ok, sign-in return probe verified)",
                    report.ingress_url
                ))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::SignIn {
            name,
            to,
            connector,
        } => {
            let person = to
                .as_deref()
                .map(|email| {
                    wiring::sign_in_recipient(
                        ctx,
                        caller.session.as_ref(),
                        asked.as_ref(),
                        connector.as_deref(),
                        email,
                    )
                })
                .transpose()?;
            let whom = to.as_deref().unwrap_or("the person asking");
            let outcome = match access.sign_in(&name, person)? {
                mcp::SignInLink::Sent => {
                    format!("Sent {whom} a link to sign in to {name}. It works for one day.")
                }
                mcp::SignInLink::Completing => {
                    format!("The sign-in of {whom} to {name} is just being completed.")
                }
                mcp::SignInLink::AlreadySignedIn => {
                    format!("Already signed in to {name}: {whom}. No link was sent.")
                }
            };
            ctx.out.line(&outcome)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::SignOut { name, email } => {
            let server = name.as_deref().map(ProjectSlug::parse).transpose()?;
            access.sign_out(server.as_ref(), email)?;
            ctx.out.line("Signed out.")?;
            Ok(ExitCode::SUCCESS)
        }
        Command::List { json } => {
            let servers = access.servers()?;
            list(ctx, servers, json)
        }
        Command::ListTools { name, json } => {
            let (scrub, tools) = match access.list_tools(&name)? {
                mcp::Operation::Done(value) => value,
                mcp::Operation::Consent(consent) => return prompt(ctx, consent, json),
            };
            if json {
                ctx.out.json(&scrub.json(serde_json::to_value(&tools)?))?;
            } else if tools.is_empty() {
                ctx.out
                    .line(&format!("MCP server `{name}` offers no tools."))?;
            } else {
                for tool in &tools {
                    let line = match &tool.description {
                        Some(description) => format!("{}: {description}", tool.name),
                        None => tool.name.clone(),
                    };
                    ctx.out.line(&scrub.text(&line))?;
                    ctx.out
                        .line(&scrub.text(&format!("  input: {}", tool.input_schema)))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Call {
            name,
            tool,
            arguments,
        } => {
            let arguments: serde_json::Value = serde_json::from_str(&arguments)
                .ok()
                .filter(serde_json::Value::is_object)
                .ok_or_else(|| {
                    anyhow::anyhow!("--json takes the tool's arguments as one JSON object")
                })?;
            let result = match access.call(&name, &tool, arguments)? {
                mcp::Operation::Done(value) => value,
                mcp::Operation::Consent(consent) => return prompt(ctx, consent, true),
            };
            ctx.out.json(&result)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn prompt(ctx: &mut Ctx, consent: mcp::Consent, json: bool) -> anyhow::Result<ExitCode> {
    let (status, url, instruction) = match consent {
        mcp::Consent::Authorize(link) => (
            "authorization_required",
            Some(link),
            "Open this single-use link and repeat the command within ten minutes of starting sign-in.",
        ),
        mcp::Consent::Pending => (
            "pending",
            None,
            "Sign-in is pending. Repeat after approval. If the link is lost, use instrukt mcp sign-out <name> or wait for expiry and try again.",
        ),
        mcp::Consent::Exchanging => (
            "exchanging",
            None,
            "Sign-in is in progress. Repeat shortly.",
        ),
    };
    if json {
        let mut reply = serde_json::json!({"status":status});
        if let Some(link) = url {
            reply["url"] = link.into();
        }
        reply["instruction"] = instruction.into();
        ctx.out.json(&reply)?;
    } else {
        ctx.out.line(instruction)?;
        if let Some(link) = url {
            ctx.out.line(&link)?;
        }
    }
    ctx.out.could_not("MCP sign-in required")
}

fn list(
    ctx: &mut Ctx,
    entries: Vec<(Visible, Option<mcp::ServerRegistrationHint>)>,
    json: bool,
) -> anyhow::Result<ExitCode> {
    let declared = |visible: &Visible| match &visible.origin {
        Origin::Machine => "this computer".to_owned(),
        Origin::Company(company) => format!("company {company}"),
    };
    if json {
        let mut servers = Vec::with_capacity(entries.len());
        for (visible, hint) in entries {
            let mut entry = serde_json::json!({
                "name": visible.server.name.as_str(),
                "description": visible.server.description,
                "declared": match &visible.origin {
                    Origin::Machine => "machine",
                    Origin::Company(_) => "company",
                },
            });
            if let Origin::Company(company) = &visible.origin {
                entry["company"] = company.as_str().into();
            }
            if let Some(hint) = hint {
                match hint {
                    mcp::ServerRegistrationHint::Initialized {
                        client_id,
                        return_address,
                    } => {
                        entry["client_id"] = client_id.into();
                        if let Some(addr) = return_address {
                            entry["return_address"] = addr.into();
                        }
                    }
                    mcp::ServerRegistrationHint::Uninitialized { message } => {
                        entry["registration_status"] = message.into();
                    }
                }
            }
            servers.push(entry);
        }
        ctx.out.json(&servers)?;
    } else if entries.is_empty() {
        ctx.out.line("No MCP server is declared for this caller.")?;
    } else {
        for (visible, hint) in entries {
            let extra = match hint {
                Some(mcp::ServerRegistrationHint::Initialized {
                    client_id,
                    return_address: Some(addr),
                }) => format!(" [client_id={client_id}, return={addr}]"),
                Some(mcp::ServerRegistrationHint::Initialized {
                    client_id,
                    return_address: None,
                }) => format!(" [client_id={client_id}]"),
                Some(mcp::ServerRegistrationHint::Uninitialized { message }) => {
                    format!(" [{message}]")
                }
                None => String::new(),
            };
            ctx.out.line(&format!(
                "{}: {} (declared for {}){extra}",
                visible.server.name,
                visible.server.description,
                declared(&visible)
            ))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
