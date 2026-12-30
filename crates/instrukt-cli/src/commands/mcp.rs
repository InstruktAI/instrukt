//! `instrukt mcp list|list-tools|call|clients|discover|check-ingress|sign-in|sign-out`:
//! an agent reaches the MCP servers its scope declares, each call carrying the
//! login the rules select.
use std::process::ExitCode;

use crate::{context::Ctx, wiring};
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::mcp::{self, Caller, CompanyLoginState, Listed, Origin, Visible};
use jiff::Timestamp;

#[derive(Debug, clap::Args)]
pub struct McpArgs {
    /// The local operator, outside any session: see what that company's
    /// sessions see. A session without a company assignment names here the
    /// company whose own login it lists, requests or ends.
    #[arg(long, global = true, value_name = "NAME")]
    company: Option<String>,
    /// In a company conversation, use the access of whoever administers this
    /// environment for this one command, to carry out what they typed into its
    /// thread. Refused when nobody typed there during the running work.
    #[arg(long, global = true)]
    operator: bool,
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
        /// Inject a local regular file's bytes base64-encoded into a JSON field
        /// (`<field>=<path>`, dotted paths supported; max 25 MiB; refuses
        /// symlinks and overwriting existing fields) without placing bytes in
        /// CLI arguments or transcripts.
        #[arg(long = "file-base64", value_name = "FIELD=PATH")]
        file_base64: Vec<String>,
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
    /// message, or with --company-login request the link that signs the company
    /// itself in.
    SignIn {
        name: String,
        /// The member to send it to. Omit to send it to whoever is asking, or
        /// with --company-login to show the link here.
        #[arg(long, value_name = "EMAIL")]
        to: Option<String>,
        /// Outside a company conversation, with --company: the connector to reach them through.
        #[arg(long, requires = "to", value_name = "NAME")]
        connector: Option<String>,
        /// Sign in the company itself, with the account its `sign_in.company_account`
        /// names, for work that nobody asks for.
        #[arg(long)]
        company_login: bool,
    },
    /// Clear a named machine login or a company speaker's logins and cancel pending sign-in.
    SignOut {
        /// Required in machine scope. Omit only to sign out of all company servers.
        name: Option<String>,
        /// Local operator only (outside any session): email address to sign out.
        #[arg(long)]
        email: Option<String>,
        /// End the company's own login instead of a person's.
        #[arg(long, conflicts_with = "email")]
        company_login: bool,
    },
}

pub fn run(args: McpArgs, ctx: &mut Ctx, caller: Caller) -> anyhow::Result<ExitCode> {
    let asked = args
        .company
        .as_deref()
        .map(ProjectSlug::parse)
        .transpose()?;
    let caller = if args.operator {
        let own = wiring::admit_administrators_access(ctx, caller.session.as_ref())?;
        caller.for_administrator(&own, asked.as_ref())?
    } else {
        caller
    };
    let access = mcp::Access {
        home: &ctx.home,
        caller: &caller,
        company: asked.as_ref(),
        meter: &ctx.meter,
        // The administrator's own request serves no member, whoever the turn
        // it is carried out in belongs to.
        speaker: &|session| match args.operator {
            true => Ok(None),
            false => wiring::active_speaker(ctx, session),
        },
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
            company_login: true,
        } => {
            let (company, link) = access.company_sign_in(&name, |company| {
                to.as_deref()
                    .map(|email| {
                        wiring::sign_in_recipient(
                            ctx,
                            caller.session.as_ref(),
                            Some(company),
                            connector.as_deref(),
                            email,
                        )
                    })
                    .transpose()
            })?;
            let outcome = match link {
                mcp::SignInLink::Presented(link) => format!(
                    "Open this single-use link and sign in with the account {company} declares for {name}. It works for one day.\n{link}"
                ),
                mcp::SignInLink::Sent => format!(
                    "Sent {} a link to connect {company} to {name}. It works for one day.",
                    to.as_deref().unwrap_or_default()
                ),
                mcp::SignInLink::Completing => {
                    format!("The sign-in of {company} to {name} is just being completed.")
                }
                mcp::SignInLink::AlreadySignedIn => {
                    format!("{company} is already signed in to {name}. No link was made.")
                }
            };
            ctx.out.line(&outcome)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::SignIn {
            name,
            to,
            connector,
            company_login: false,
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
                mcp::SignInLink::Sent | mcp::SignInLink::Presented(_) => {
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
        Command::SignOut {
            name,
            email,
            company_login,
        } => {
            let server = name.as_deref().map(ProjectSlug::parse).transpose()?;
            let ended = if company_login {
                access.company_sign_out(server.as_ref())?
            } else {
                access.sign_out(server.as_ref(), email)?
            };
            ctx.out.line("Signed out.")?;
            if !ended.access_kept_at_provider.is_empty() {
                ctx.out.line(&format!(
                    "The login is gone from this computer. The authorization server was not asked to end the access for {}, because that could end another login kept here. The account's holder can end it there.",
                    ended.access_kept_at_provider.join(", ")
                ))?;
            }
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
            file_base64,
        } => {
            let mut arguments: serde_json::Value = serde_json::from_str(&arguments)
                .ok()
                .filter(serde_json::Value::is_object)
                .ok_or_else(|| {
                    anyhow::anyhow!("--json takes the tool's arguments as one JSON object")
                })?;
            for spec in &file_base64 {
                inject_file_base64(&mut arguments, spec)?;
            }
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

fn list(ctx: &mut Ctx, entries: Vec<Listed>, json: bool) -> anyhow::Result<ExitCode> {
    let declared = |visible: &Visible| match &visible.origin {
        Origin::Machine => "this computer".to_owned(),
        Origin::Company(company) => format!("company {company}"),
    };
    if json {
        let mut servers = Vec::with_capacity(entries.len());
        for Listed {
            visible,
            registration: hint,
            company_login,
        } in entries
        {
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
            if let Some(login) = company_login {
                entry["company_login"] = serde_json::to_value(login)?;
            }
            servers.push(entry);
        }
        ctx.out.json(&servers)?;
    } else if entries.is_empty() {
        ctx.out.line("No MCP server is declared for this caller.")?;
    } else {
        for Listed {
            visible,
            registration: hint,
            company_login,
        } in entries
        {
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
            if let Some(login) = company_login {
                ctx.out.line(&format!("  {}", company_login_line(&login)))?;
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn company_login_line(login: &mcp::CompanyLoginStatus) -> String {
    let state = match &login.state {
        CompanyLoginState::SignedIn {
            account,
            signed_in_at,
            renewed_at,
        } => {
            let renewed = renewed_at
                .as_deref()
                .map(|at| format!(", last renewed {at}"))
                .unwrap_or_default();
            format!("company login: signed in as {account} since {signed_in_at}{renewed}")
        }
        CompanyLoginState::Pending { expires_at } => {
            format!("company login: sign-in pending, its link works until {expires_at}")
        }
        CompanyLoginState::Needed { command } => {
            format!("company login: sign-in needed, request a link with `{command}`")
        }
    };
    match &login.last_sign_in {
        Some(last) => {
            let cause = last
                .cause
                .as_deref()
                .map(|cause| format!(": {cause}"))
                .unwrap_or_default();
            format!("{state}; the latest sign-in ended as {}{cause}", last.ended)
        }
        None => state,
    }
}

/// Reads a bounded regular local file (max 25 MiB, refusing symlinks) and
/// injects its base64-encoded bytes into `arguments` at the dotted field path
/// named before `=` in `spec` (`<field>=<path>`), refusing to overwrite an
/// already-present field.
fn inject_file_base64(arguments: &mut serde_json::Value, spec: &str) -> anyhow::Result<()> {
    use base64::Engine as _;
    use std::io::Read as _;

    const MAX_MCP_FILE_BYTES: u64 = 25 * 1024 * 1024;

    let Some((field_path, file_path_str)) = spec.split_once('=') else {
        anyhow::bail!("--file-base64 expects `<field>=<path>`");
    };
    let segments: Vec<&str> = field_path.split('.').collect();
    if segments.is_empty() || segments.iter().any(|s| s.trim().is_empty()) {
        anyhow::bail!("--file-base64 field path must be non-empty dotted segments");
    }
    if file_path_str.trim().is_empty() {
        anyhow::bail!("--file-base64 file path must be non-empty");
    }
    let path = std::path::Path::new(file_path_str);
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| anyhow::anyhow!("cannot inspect `--file-base64` file: {e}"))?;
    if meta.file_type().is_symlink() {
        anyhow::bail!("--file-base64 refuses symbolic links");
    }
    if !meta.file_type().is_file() {
        anyhow::bail!("--file-base64 requires a regular file");
    }
    if meta.len() > MAX_MCP_FILE_BYTES {
        anyhow::bail!("--file-base64 file exceeds maximum 25 MiB size limit");
    }
    let file = std::fs::File::open(path)
        .map_err(|e| anyhow::anyhow!("cannot open `--file-base64` file: {e}"))?;
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take(MAX_MCP_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| anyhow::anyhow!("cannot read `--file-base64` file: {e}"))?;
    if bytes.len() as u64 > MAX_MCP_FILE_BYTES {
        anyhow::bail!("--file-base64 file exceeds maximum 25 MiB size limit");
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);

    let mut current = arguments;
    for segment in &segments[..segments.len() - 1] {
        let obj = current.as_object_mut().ok_or_else(|| {
            anyhow::anyhow!("--file-base64 intermediate segment `{segment}` is not a JSON object")
        })?;
        current = obj
            .entry((*segment).to_owned())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    }
    let leaf = segments[segments.len() - 1];
    let obj = current
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("--file-base64 parent of `{leaf}` is not a JSON object"))?;
    if obj.contains_key(leaf) {
        anyhow::bail!("--file-base64 refuses to overwrite existing JSON field `{field_path}`");
    }
    obj.insert(leaf.to_owned(), serde_json::Value::String(encoded));
    Ok(())
}
