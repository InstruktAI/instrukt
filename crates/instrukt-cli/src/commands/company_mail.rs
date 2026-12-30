//! `instrukt company mail show|fetch|evidence|retry|clients|sign-in|sign-out|status|sync`:
//! event-confined shared-mailbox inspection, original PDF download (`0600`),
//! isolated + screened evidence extraction, and company inbox OAuth/watch
//! management (`project/instrukt/spec/feature/company/mail-arrival-events`).

use std::path::PathBuf;
use std::process::ExitCode;

use instrukt_company::mail_inbox::{
    EvidenceTarget, InboxLoginState, MailOutcomeError, ensure_inbox_registration, fetch_pdf,
    list_inbox_status, outcome_label, read_evidence, retry_event, show_message, sign_out_inbox,
    start_inbox_sign_in, sync_one_inbox,
};
use instrukt_core::config::Configuration;
use instrukt_core::ids::ProjectSlug;

use crate::context::Ctx;
use crate::wiring;

#[derive(Debug, clap::Subcommand)]
pub enum CompanyMailCommand {
    /// Inspect safe structural MIME metadata for a verified `company.mail.received`
    /// event without disclosing sender, subject, raw filename, or body text.
    Show {
        /// Exact `company.mail.received` event ID.
        event_id: String,
        /// Target company slug (optional inside a company session; refused if naming another company).
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Emit the structural summary as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Download verified original `%PDF-` attachment bytes for a MIME part to a
    /// new owner-only (`0600`) file, printing only SHA-256 digest and size.
    Fetch {
        /// Exact `company.mail.received` event ID.
        event_id: String,
        /// Immutable MIME `part_id` reported by `instrukt company mail show`.
        #[arg(long, value_name = "PART_ID")]
        part: String,
        /// New output path for the original PDF bytes (refuses existing files and symlinks).
        #[arg(long, value_name = "PATH")]
        output: PathBuf,
        /// Target company slug (optional inside a company session; refused if naming another company).
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Emit the fetch receipt as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Extract plain text from the verified message body or PDF part and release
    /// it only if fail-closed untrusted-text screening judges it `safe`.
    Evidence {
        /// Exact `company.mail.received` event ID.
        event_id: String,
        /// Extract and screen the message text body (`text/plain` or HTML-stripped).
        #[arg(long, conflicts_with = "part", required_unless_present = "part")]
        body: bool,
        /// Extract and screen text from a verified PDF MIME part via isolated `pdftotext`.
        #[arg(long, value_name = "PART_ID", conflicts_with = "body")]
        part: Option<String>,
        /// Target company slug (optional inside a company session; refused if naming another company).
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Emit the screened evidence or closed outcome as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Re-emit a fresh `company.mail.received` occurrence on the same message
    /// subject referencing the original event ID via `causationid`.
    Retry {
        /// Exact `company.mail.received` event ID.
        event_id: String,
        /// Target company slug (optional inside a company session; refused if naming another company).
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Emit the retry event summary as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Initialize and list OAuth redirect URIs for a company's declared `inboxes`.
    Clients {
        /// Target company slug.
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Emit the client registrations as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Start OAuth sign-in for a company's designated shared inbox account.
    SignIn {
        /// Declared inbox key under `inboxes.<key>`.
        inbox: ProjectSlug,
        /// Target company slug.
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Emit the sign-in link details as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Clear the stored OAuth login and cancel pending sign-in for one company inbox.
    SignOut {
        /// Declared inbox key under `inboxes.<key>`.
        inbox: ProjectSlug,
        /// Target company slug.
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
    },
    /// Show non-secret login, cursor, watch expiry, and push standing for a company's `inboxes`.
    Status {
        /// Target company slug.
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Emit the status entries as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run one explicit operator catch-up sync for one declared company inbox.
    Sync {
        /// Declared inbox key under `inboxes.<key>`.
        inbox: ProjectSlug,
        /// Target company slug.
        #[arg(long, value_name = "COMPANY")]
        company: Option<ProjectSlug>,
        /// Emit the sync summary as JSON.
        #[arg(long)]
        json: bool,
    },
}

fn resolve_target_company(
    bound_company: Option<&ProjectSlug>,
    asked: Option<&ProjectSlug>,
) -> anyhow::Result<ProjectSlug> {
    match (bound_company, asked) {
        (Some(own), Some(asked)) if own != asked => {
            anyhow::bail!(
                "--company {asked} names another company than this session works for ({own}); mail access is confined to the session's own company"
            );
        }
        (Some(own), _) => Ok(own.clone()),
        (None, Some(asked)) => Ok(asked.clone()),
        (None, None) => {
            anyhow::bail!("--company <name> is required outside a company-bound session")
        }
    }
}

fn emit_outcome_error(
    ctx: &mut Ctx,
    err: MailOutcomeError,
    json: bool,
) -> anyhow::Result<ExitCode> {
    if json {
        ctx.out.json(&err)?;
    } else {
        ctx.out
            .line(&format!("{}: {}", outcome_label(err.outcome), err.message))?;
    }
    Ok(ExitCode::FAILURE)
}

pub fn run(
    command: CompanyMailCommand,
    ctx: &mut Ctx,
    bound_company: Option<&ProjectSlug>,
) -> anyhow::Result<ExitCode> {
    let now = ctx.clock.now();
    match command {
        CompanyMailCommand::Show {
            event_id,
            company,
            json,
        } => {
            let company = resolve_target_company(bound_company, company.as_ref())?;
            match show_message(&ctx.home, &company, &event_id, &ctx.meter, now) {
                Ok(res) => {
                    if json {
                        ctx.out.json(&res)?;
                    } else {
                        ctx.out.line(&format!(
                            "event={} company={} inbox={} message={} has_body={} parts={}",
                            res.event_id,
                            res.company,
                            res.inbox,
                            res.message_id,
                            res.has_body,
                            res.parts.len()
                        ))?;
                        for part in &res.parts {
                            ctx.out.line(&format!(
                                "  part={} media_type={} size_bytes={} pdf_eligible={}",
                                part.part_id, part.media_type, part.size_bytes, part.pdf_eligible
                            ))?;
                        }
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(err) => emit_outcome_error(ctx, err, json),
            }
        }
        CompanyMailCommand::Fetch {
            event_id,
            part,
            output,
            company,
            json,
        } => {
            let company = resolve_target_company(bound_company, company.as_ref())?;
            match fetch_pdf(
                &ctx.home, &company, &event_id, &part, &output, &ctx.meter, now,
            ) {
                Ok(res) => {
                    if json {
                        ctx.out.json(&res)?;
                    } else {
                        ctx.out.line(&format!(
                            "saved part={} sha256={} size_bytes={} path={}",
                            res.part_id, res.sha256, res.size_bytes, res.path
                        ))?;
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(err) => emit_outcome_error(ctx, err, json),
            }
        }
        CompanyMailCommand::Evidence {
            event_id,
            body,
            part,
            company,
            json,
        } => {
            let company = resolve_target_company(bound_company, company.as_ref())?;
            let target = if body {
                EvidenceTarget::Body
            } else {
                EvidenceTarget::Part(part.as_deref().unwrap_or_default())
            };
            let screening = wiring::text_screening();
            match read_evidence(
                &ctx.home,
                &company,
                &event_id,
                target,
                Some(&screening),
                &ctx.meter,
                ctx.clock.shared(),
            ) {
                Ok(res) => {
                    if json {
                        ctx.out.json(&res)?;
                    } else {
                        ctx.out.line(&format!(
                            "outcome=safe source={} sha256={} (untrusted screened evidence follows)",
                            res.source, res.sha256
                        ))?;
                        ctx.out.line(&res.untrusted_evidence)?;
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(err) => emit_outcome_error(ctx, err, json),
            }
        }
        CompanyMailCommand::Retry {
            event_id,
            company,
            json,
        } => {
            let company = resolve_target_company(bound_company, company.as_ref())?;
            match retry_event(&ctx.home, &company, &event_id, now) {
                Ok(res) => {
                    if json {
                        ctx.out.json(&res)?;
                    } else {
                        ctx.out.line(&format!(
                            "re-emitted event={} original={} inbox={} message={}",
                            res.retry_event_id, res.original_event_id, res.inbox, res.message_id
                        ))?;
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(err) => emit_outcome_error(ctx, err, json),
            }
        }
        CompanyMailCommand::Clients { company, json } => {
            let company = resolve_target_company(bound_company, company.as_ref())?;
            let cfg = Configuration::load_company(&ctx.home, &company)?;
            let inboxes = cfg.inboxes()?;
            let mut regs = Vec::with_capacity(inboxes.len());
            for inbox in &inboxes {
                regs.push(
                    ensure_inbox_registration(&ctx.home, &company, inbox, now)
                        .map_err(|e| anyhow::anyhow!("{e}"))?,
                );
            }
            if json {
                ctx.out.json(&regs)?;
            } else if regs.is_empty() {
                ctx.out
                    .line(&format!("No company inboxes declared for `{company}`."))?;
            } else {
                for reg in &regs {
                    let ret = reg
                        .return_address
                        .as_deref()
                        .unwrap_or("(set ingress.url to form return address)");
                    ctx.out.line(&format!(
                        "{}: address={} client_id={} return_address={ret}",
                        reg.inbox, reg.address, reg.client_id
                    ))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        CompanyMailCommand::SignIn {
            inbox,
            company,
            json,
        } => {
            let company = resolve_target_company(bound_company, company.as_ref())?;
            let cfg = Configuration::load_company(&ctx.home, &company)?;
            let inboxes = cfg.inboxes()?;
            let target = inboxes
                .into_iter()
                .find(|i| i.key == inbox)
                .ok_or_else(|| {
                    anyhow::anyhow!("inbox `{inbox}` is not declared for `{company}`")
                })?;
            let started = start_inbox_sign_in(&ctx.home, &company, &target, now)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if json {
                ctx.out.json(&started)?;
            } else {
                ctx.out.line(&format!(
                    "Open this single-use link signed in as {} (expires {}):",
                    started.address, started.expires_at
                ))?;
                ctx.out.line(&started.authorize_url)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        CompanyMailCommand::SignOut { inbox, company } => {
            let company = resolve_target_company(bound_company, company.as_ref())?;
            let removed = sign_out_inbox(&ctx.home, &company, &inbox, now, Some(&ctx.meter))
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if removed {
                ctx.out.line(&format!(
                    "Cleared company inbox login for `{company}/{inbox}`."
                ))?;
            } else {
                ctx.out
                    .line(&format!("No stored login found for `{company}/{inbox}`."))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        CompanyMailCommand::Status { company, json } => {
            let company = resolve_target_company(bound_company, company.as_ref())?;
            let entries =
                list_inbox_status(&ctx.home, &company, now).map_err(anyhow::Error::msg)?;
            if json {
                ctx.out.json(&entries)?;
            } else if entries.is_empty() {
                ctx.out
                    .line(&format!("No company inboxes declared for `{company}`."))?;
            } else {
                for entry in &entries {
                    let login_str = match &entry.login {
                        InboxLoginState::SignedIn { account, .. } if !account.is_empty() => {
                            format!("signed_in({account})")
                        }
                        InboxLoginState::SignedIn { .. } => "signed_in".to_owned(),
                        InboxLoginState::Pending { expires_at } => {
                            format!("pending(expires={expires_at})")
                        }
                        InboxLoginState::Needed => "needed".to_owned(),
                    };
                    ctx.out.line(&format!(
                        "{}: provider={} enabled={} login={} cursor_present={} watch_expiration={} last_push={} auth_alerted={} delivery_alerted={}",
                        entry.inbox,
                        entry.provider,
                        entry.enabled,
                        login_str,
                        entry.cursor_present,
                        entry.watch_expiration.as_deref().unwrap_or("none"),
                        entry.last_push_at.as_deref().unwrap_or("none"),
                        entry.auth_alerted,
                        entry.delivery_alerted
                    ))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        CompanyMailCommand::Sync {
            inbox,
            company,
            json,
        } => {
            let company = resolve_target_company(bound_company, company.as_ref())?;
            let summary = sync_one_inbox(&ctx.home, &company, &inbox, &ctx.meter, now)
                .map_err(anyhow::Error::msg)?;
            if json {
                ctx.out.json(&summary)?;
            } else {
                let mut line = format!(
                    "synced {}/{}: watch_renewed={} events_appended={} cursor_recovered={}",
                    summary.company,
                    summary.inbox,
                    summary.watch_renewed,
                    summary.events_appended,
                    summary.cursor_recovered
                );
                if let Some(ref err) = summary.watch_error {
                    line.push_str(&format!(" watch_error={err}"));
                }
                ctx.out.line(&line)?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
