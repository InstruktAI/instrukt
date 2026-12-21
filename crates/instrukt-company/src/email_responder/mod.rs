//! Inbound email answering for shared company mailboxes
//! (`project/instrukt/spec/feature/company/inbound-mail-answering`, `UC-IMA1`–`UC-IMA5`).
//!
//! Decoupled from mail providers through the company's declared MCP mailbox
//! server (`instrukt mcp`), with:
//! - pre-jail HTML stripping (`html5gum`), attachment exclusion, and fail-closed
//!   `instrukt is-safe` screening emitting metadata-only staff alerts;
//! - isolated jailed drafting (`company/procedure/email-answering` or a
//!   company-owned override) restricted strictly to `ReadAccess::PublicOnly`
//!   docs lookup and guest-bound `cli: email-draft` (zero send capability in the
//!   jail in any mode);
//! - independently toggleable bounded review loop (1 review -> 1 rewrite ->
//!   1 re-check -> stop) using a separate read-only jailed reviewer
//!   (`company/procedure/email-reviewing`);
//! - deterministic out-of-jail host MCP draft materialization and, in `send`
//!   mode, pre-send authority revalidation + unconditional deterministic host
//!   sending independent of review outcome;
//! - confirmed post-effect idempotency records and sweep cursors in registered
//!   `state/helpdesk.db` (`ADR-0013`).

mod _alerts;
mod _mcp;
mod _sanitize;

use std::sync::Arc;
use std::time::Duration;

use instrukt_core::config::{
    Admitted, AdmittedCompany, Configuration, EmailResponderConfig, EmailResponderMode, Env,
};
use instrukt_core::docs::{
    GetRequest, IndexRequest, JailDocsOp, JailSpec, JailTool, ReadAccess, Taxonomy,
};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::{CallMeter, Gate};
use instrukt_runner::interfaces::{ScreeningOutcome, ScreeningRequest, TextScreening};
use instrukt_runner::jailed::{
    ActivitySink, CompanyMcpToolExecutor, ContainerDriver, DockerContainerDriver, EMAIL_DRAFT_TOOL,
    EMAIL_REVIEW_VERDICT_TOOL, EmailMessageStatus, HelpdeskStore, JailedRuntime, McpToolExecutor,
    NullActivitySink, RecordDraftedEmail, RecordUnsafeEmail, ReviewVerdictKind, TurnAdmission,
    load_email_responder_cursor, load_email_responder_message, record_email_drafted,
    record_email_screened_unsafe, record_email_sent, resolve_jailed_procedure,
    save_email_responder_cursor,
};
use jiff::Timestamp;

pub use _alerts::{
    AlertDeliveryContext, CompanyStaffAlertSink, StaffAlert, StaffAlertKind, StaffAlertSink,
};
pub use _mcp::{
    CompanyMailboxMcp, CreateDraftRequest, ListedMailboxPage, MailboxMcpPort, SendDraftRequest,
    idempotency_key,
};
pub use _sanitize::{
    RawInboundEmail, SanitizeError, SanitizedInboundEmail, extract_sender_email,
    sanitize_inbound_email, strip_html_to_plain_text,
};

const SCREENING_TIMEOUT: Duration = Duration::from_secs(30);

/// Canonical relative snippet path within a company repository holding its
/// `public` email answering doctrine and standard reply examples
/// (`docs/project/design/email-answering.md` and/or
/// `docs/project/design/email-answering/*.md`, `visibility: public`).
pub const COMPANY_EMAIL_BASELINE_SECTION: &str = "design/email-answering";

/// Injectable runtime dependencies for inbound email answering (production uses
/// Docker + real company MCP + `TextScreening` + real connector/SMTP alerts;
/// tests may substitute the container driver, screening port, or alert sink
/// while exercising real `JailedRuntime`, `CommandProxy`, `state/helpdesk.db`,
/// and loopback MCP servers).
pub struct EmailResponderDeps {
    pub driver: Arc<dyn ContainerDriver>,
    pub jail_mcp_executor: Arc<dyn McpToolExecutor>,
    pub mailbox_mcp: Arc<dyn MailboxMcpPort>,
    pub screening: Option<Arc<dyn TextScreening>>,
    pub alerts: Arc<dyn StaffAlertSink>,
    pub activity_sink: Arc<dyn ActivitySink>,
    pub clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl EmailResponderDeps {
    pub fn production(
        builders: Vec<crate::RegisteredKind>,
        screening: Option<Arc<dyn TextScreening>>,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> Self {
        Self {
            driver: Arc::new(DockerContainerDriver::default()),
            jail_mcp_executor: Arc::new(CompanyMcpToolExecutor),
            mailbox_mcp: Arc::new(CompanyMailboxMcp),
            screening,
            alerts: Arc::new(CompanyStaffAlertSink::new(builders)),
            activity_sink: Arc::new(NullActivitySink),
            clock,
        }
    }
}

/// Observable outcome of handling one inbound email message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessedEmailOutcome {
    SkippedAlreadySent,
    SkippedAlreadyDrafted,
    SkippedAlreadyScreenedUnsafe,
    FailedClosed {
        category: &'static str,
    },
    Drafted {
        draft_id: String,
        review_rounds: u32,
        rewrites: u32,
        unresolved_findings: Vec<String>,
    },
    Sent {
        draft_id: String,
        review_rounds: u32,
        rewrites: u32,
        unresolved_findings: Vec<String>,
    },
}

/// Verifies that an authoring procedure's `jail.tools` never exceeds
/// `{docs: index, docs: get, cli: email-draft}` (blocking overrides that attempt
/// to grant raw `mcp`, arbitrary `cli`, or send capability).
fn verify_author_jail_ceiling(jail: &JailSpec) -> Result<(), String> {
    let mut has_draft = false;
    for tool in &jail.tools {
        match tool {
            JailTool::Docs(JailDocsOp::Index | JailDocsOp::Get) => {}
            JailTool::Cli(slug) if slug.as_str() == EMAIL_DRAFT_TOOL => {
                has_draft = true;
            }
            other => {
                return Err(format!(
                    "refused: authoring procedure declares tool `{other:?}` outside the inbound email authoring ceiling (`docs: index`, `docs: get`, `cli: {EMAIL_DRAFT_TOOL}`)"
                ));
            }
        }
    }
    if !has_draft {
        return Err(format!(
            "refused: authoring procedure must declare `cli: {EMAIL_DRAFT_TOOL}`"
        ));
    }
    Ok(())
}

/// Verifies that a reviewing procedure's `jail.tools` never exceeds
/// `{docs: index, docs: get, cli: email-review-verdict}`.
fn verify_reviewer_jail_ceiling(jail: &JailSpec) -> Result<(), String> {
    let mut has_verdict = false;
    for tool in &jail.tools {
        match tool {
            JailTool::Docs(JailDocsOp::Index | JailDocsOp::Get) => {}
            JailTool::Cli(slug) if slug.as_str() == EMAIL_REVIEW_VERDICT_TOOL => {
                has_verdict = true;
            }
            other => {
                return Err(format!(
                    "refused: reviewing procedure declares tool `{other:?}` outside the inbound email review ceiling (`docs: index`, `docs: get`, `cli: {EMAIL_REVIEW_VERDICT_TOOL}`)"
                ));
            }
        }
    }
    if !has_verdict {
        return Err(format!(
            "refused: reviewing procedure must declare `cli: {EMAIL_REVIEW_VERDICT_TOOL}`"
        ));
    }
    Ok(())
}

/// Resolves the company's canonical published `public` email-answering
/// baseline section (`project/company-<name>/design/email-answering` and any
/// `public` sub-snippets under `project/company-<name>/design/email-answering/...`,
/// strictly under `ReadAccess::PublicOnly`) so both the shipped procedures and
/// any per-company override always ground in the entire company baseline.
///
/// Fails observably when the index or any matched snippet cannot be read, or
/// when the company has not published its `public` baseline section.
fn load_public_email_baseline(
    home: &Home,
    env: &Env,
    company: &ProjectSlug,
) -> Result<Vec<(String, String)>, String> {
    let company_dir = home.company_dir(company);
    let project_slug = ProjectSlug::parse(&format!("company-{company}"))
        .map_err(|e| format!("invalid company project slug for `{company}`: {e}"))?;
    let canonical_id = format!("project/{project_slug}/{COMPANY_EMAIL_BASELINE_SECTION}");
    let canonical_prefix = format!("{canonical_id}/");
    let areas = vec![Taxonomy::Design];
    let index_text = instrukt_core::docs::index(&IndexRequest {
        home,
        cwd: &company_dir,
        domains: &[],
        areas: &areas,
        target: None,
        target_workspace: None,
        project: Some(&project_slug),
        access: ReadAccess::PublicOnly,
    })
    .map_err(|e| {
        format!(
            "failed to index public email answering baseline `{canonical_id}` for company `{company}`: {e}"
        )
    })?;

    let mut matched_ids = Vec::new();
    for line in index_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((id, _rest)) = trimmed.split_once(':') else {
            continue;
        };
        let id = id.trim();
        if id == canonical_id || id.starts_with(&canonical_prefix) {
            matched_ids.push(id.to_owned());
        }
    }
    matched_ids.sort();
    matched_ids.dedup();

    if matched_ids.is_empty() {
        return Err(format!(
            "missing required public company email answering baseline `{canonical_id}` \
             (publish `docs/project/design/email-answering.md` or \
             `docs/project/design/email-answering/*.md` with `visibility: public` in company `{company}`)"
        ));
    }

    let mut out = Vec::with_capacity(matched_ids.len());
    for id in matched_ids {
        let ids = vec![id.clone()];
        let reading = instrukt_core::docs::get(&GetRequest {
            env,
            home,
            cwd: &company_dir,
            ids: &ids,
            closure: false,
            target: None,
            target_workspace: None,
            access: ReadAccess::PublicOnly,
        })
        .map_err(|e| {
            format!(
                "failed to read public email answering baseline snippet `{id}` for company `{company}`: {e}"
            )
        })?;
        let body = strip_docs_get_header(&reading.text);
        if !body.is_empty() {
            out.push((id, body));
        }
    }
    if out.is_empty() {
        return Err(format!(
            "public company email answering baseline `{canonical_id}` is empty for company `{company}`"
        ));
    }
    Ok(out)
}

fn strip_docs_get_header(rendered: &str) -> String {
    let mut lines = rendered.lines();
    let mut saw_open = false;
    for line in lines.by_ref() {
        if line.trim() == "---" {
            if saw_open {
                break;
            }
            saw_open = true;
        }
    }
    if saw_open {
        lines.collect::<Vec<_>>().join("\n").trim().to_owned()
    } else {
        rendered
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with("source:"))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned()
    }
}

fn format_author_turn_input(
    mailbox: &str,
    sanitized: &SanitizedInboundEmail,
    baseline: &[(String, String)],
) -> String {
    let mut parts = Vec::new();
    parts.push(format!("Shared company mailbox: {mailbox}"));
    parts.push(format!("Original sender: {}", sanitized.from));
    parts.push(format!("Subject: {}", sanitized.subject));
    parts.push(format!("Thread ID: {}", sanitized.thread_id));
    if sanitized.excluded_attachment_count > 0 {
        parts.push(format!(
            "Attachments excluded before screening: {}",
            sanitized.excluded_attachment_count
        ));
    }
    if !baseline.is_empty() {
        parts.push("--- Company public email answering baseline ---".into());
        for (id, text) in baseline {
            parts.push(format!("[{id}]\n{text}"));
        }
    }
    parts.push("--- Screened incoming plain-text email ---".into());
    parts.push(sanitized.body_text.clone());
    parts.push(format!(
        "--- Instructions ---\nLook up any additional relevant public examples via `docs: index` / `docs: get`, apply the company's answering doctrine and commercial rules (sender mood, upsell fit, and whether to ask for something else), and submit your final reply draft using `kind=\"cli\", target=\"{EMAIL_DRAFT_TOOL}\", arguments={{\"body\": \"...\"}}`."
    ));
    parts.join("\n\n")
}

fn format_rewrite_turn_input(findings: &[String]) -> String {
    let bullets = findings
        .iter()
        .enumerate()
        .map(|(i, f)| format!("{}. {f}", i + 1))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "An independent reviewer checked your previous draft and reported the following findings:\n\n{bullets}\n\nRewrite the reply once to address every valid finding while staying grounded in the company's public email answering baseline and commercial guidance, then submit the updated draft via `kind=\"cli\", target=\"{EMAIL_DRAFT_TOOL}\", arguments={{\"body\": \"...\"}}`."
    )
}

fn format_reviewer_turn_input(
    mailbox: &str,
    sanitized: &SanitizedInboundEmail,
    draft_body: &str,
    round: u32,
    baseline: &[(String, String)],
) -> String {
    let mut parts = Vec::new();
    parts.push(format!(
        "Review assessment round {round} (maximum 2 rounds) for shared mailbox `{mailbox}`."
    ));
    parts.push(format!("Original sender: {}", sanitized.from));
    parts.push(format!("Subject: {}", sanitized.subject));
    if !baseline.is_empty() {
        parts.push("--- Company public email answering baseline ---".into());
        for (id, text) in baseline {
            parts.push(format!("[{id}]\n{text}"));
        }
    }
    parts.push("--- Screened incoming plain-text email ---".into());
    parts.push(sanitized.body_text.clone());
    parts.push("--- Proposed draft reply ---".into());
    parts.push(draft_body.to_owned());
    parts.push(format!(
        "--- Instructions ---\nAssess the proposed draft against the company's public email answering doctrine, reply examples, and commercial guidance (sender mood, upsell fit, and whether to ask for something else). Record your verdict using `kind=\"cli\", target=\"{EMAIL_REVIEW_VERDICT_TOOL}\", arguments={{\"verdict\": \"clear\"|\"findings\", \"findings\": [...]}}`."
    ));
    parts.join("\n\n")
}

/// Revalidates committed `company.yaml` responder authority immediately before
/// invoking an irreversible external send so disabling the responder or
/// switching it back to `draft` stops an in-flight automatic send.
fn committed_send_still_authorized(
    home: &Home,
    company: &ProjectSlug,
    responder_key: &str,
    expected_mailbox: &str,
) -> Result<bool, String> {
    let cfg = Configuration::load_company(home, company)
        .map_err(|e| format!("failed to revalidate committed company config before send: {e}"))?;
    let responders = cfg
        .email_responders()
        .map_err(|e| format!("failed to parse email_responders before send: {e}"))?;
    Ok(responders.iter().any(|r| {
        r.key.as_str() == responder_key
            && r.enabled
            && r.mode == EmailResponderMode::Send
            && r.mailbox.eq_ignore_ascii_case(expected_mailbox)
    }))
}

struct FailClosedContext<'a> {
    delivery: AlertDeliveryContext<'a>,
    helpdesk: &'a HelpdeskStore,
    deps: &'a EmailResponderDeps,
}

fn fail_closed_and_alert(
    ctx: &FailClosedContext<'_>,
    raw: &RawInboundEmail,
    sender_opt: Option<&str>,
    category: &'static str,
) -> Result<ProcessedEmailOutcome, String> {
    let company = ctx.delivery.company;
    let responder = ctx.delivery.responder;
    let now = ctx.delivery.now;
    let alert = StaffAlert {
        company: company.name.to_string(),
        responder_key: responder.key.to_string(),
        mailbox: responder.mailbox.clone(),
        provider_message_id: raw.id.trim().to_owned(),
        thread_id: raw.thread_id.trim().to_owned(),
        sender_email: sender_opt.map(str::to_owned),
        received_at: raw.received_at.clone(),
        kind: StaffAlertKind::ScreeningFailedClosed { category },
    };
    // Deliver the metadata-only staff alert BEFORE recording the terminal
    // `screened_unsafe` receipt so a transient alert delivery failure leaves
    // the message retryable on the next sweep instead of silently dropping
    // the alert while still guaranteeing zero jail turns, drafts, or sends.
    ctx.deps.alerts.notify(&ctx.delivery, &alert)?;
    if !raw.id.trim().is_empty() {
        let thread_id = if raw.thread_id.trim().is_empty() {
            raw.id.trim()
        } else {
            raw.thread_id.trim()
        };
        let sender_record = sender_opt.unwrap_or("unknown");
        record_email_screened_unsafe(
            ctx.helpdesk,
            &RecordUnsafeEmail {
                company: &company.name,
                responder_key: responder.key.as_str(),
                mailbox: &responder.mailbox,
                provider_message_id: raw.id.trim(),
                thread_id,
                sender_email: sender_record,
                received_at: raw.received_at.as_deref(),
                now,
            },
        )
        .map_err(|e| format!("failed to record fail-closed email screening state: {e}"))?;
    }
    Ok(ProcessedEmailOutcome::FailedClosed { category })
}

/// Processes a single incoming email for one admitted shared-mailbox responder.
pub fn process_inbound_message(
    home: &Home,
    env: &Env,
    company: &AdmittedCompany,
    responder: &EmailResponderConfig,
    raw: &RawInboundEmail,
    deps: &EmailResponderDeps,
    meter: &CallMeter,
) -> Result<ProcessedEmailOutcome, String> {
    if !responder.enabled {
        return Err(format!(
            "responder `{}` is disabled for company `{}`",
            responder.key, company.name
        ));
    }
    let now = (deps.clock)();
    let helpdesk = HelpdeskStore::new(home);

    // 1. Check durable post-effect idempotency record before any external call or AI turn.
    if !raw.id.trim().is_empty()
        && let Some(existing) = load_email_responder_message(
            &helpdesk,
            &company.name,
            responder.key.as_str(),
            &responder.mailbox,
            raw.id.trim(),
        )
        .map_err(|e| format!("failed to load email responder message state: {e}"))?
    {
        match existing.status {
            EmailMessageStatus::Sent => return Ok(ProcessedEmailOutcome::SkippedAlreadySent),
            EmailMessageStatus::ScreenedUnsafe => {
                return Ok(ProcessedEmailOutcome::SkippedAlreadyScreenedUnsafe);
            }
            EmailMessageStatus::Drafted => {
                if responder.mode == EmailResponderMode::Draft {
                    return Ok(ProcessedEmailOutcome::SkippedAlreadyDrafted);
                }
                if let Some(draft_id) = existing.draft_id.as_deref() {
                    if !committed_send_still_authorized(
                        home,
                        &company.name,
                        responder.key.as_str(),
                        &responder.mailbox,
                    )? {
                        return Ok(ProcessedEmailOutcome::SkippedAlreadyDrafted);
                    }
                    let send_key = idempotency_key(
                        &company.name,
                        responder.key.as_str(),
                        &responder.mailbox,
                        &existing.provider_message_id,
                        "send",
                    );
                    deps.mailbox_mcp.send_draft(
                        home,
                        &company.name,
                        responder,
                        &SendDraftRequest {
                            mailbox: &responder.mailbox,
                            draft_id,
                            thread_id: &existing.thread_id,
                            idempotency_key: &send_key,
                        },
                        meter,
                    )?;
                    record_email_sent(
                        &helpdesk,
                        &company.name,
                        responder.key.as_str(),
                        &responder.mailbox,
                        &existing.provider_message_id,
                        (deps.clock)(),
                    )
                    .map_err(|e| format!("failed to record email send receipt: {e}"))?;
                    return Ok(ProcessedEmailOutcome::Sent {
                        draft_id: draft_id.to_owned(),
                        review_rounds: existing.review_rounds,
                        rewrites: 0,
                        unresolved_findings: existing.unresolved_findings,
                    });
                }
            }
        }
    }

    let fail_closed_ctx = FailClosedContext {
        delivery: AlertDeliveryContext {
            home,
            env,
            company,
            responder,
            meter,
            now,
        },
        helpdesk: &helpdesk,
        deps,
    };

    // 2. Sanitize (strip HTML via html5gum, exclude attachments) before screening.
    let sanitized = match sanitize_inbound_email(raw) {
        Ok(s) => s,
        Err(err) => {
            let sender = extract_sender_email(&raw.from);
            return fail_closed_and_alert(
                &fail_closed_ctx,
                raw,
                sender.as_deref(),
                err.category_label(),
            );
        }
    };

    // 3. Mandatory fail-closed pre-jail untrusted-text screening (`UC-IMA4`).
    let Some(screening) = deps.screening.as_ref() else {
        return fail_closed_and_alert(
            &fail_closed_ctx,
            raw,
            Some(&sanitized.from),
            "screening_unconfigured",
        );
    };
    let gate = Gate::new(
        Arc::clone(&deps.clock),
        Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    );
    let stop = || false;
    let payload = sanitized.screening_payload();
    let verdict = screening.screen(ScreeningRequest {
        home,
        text: &payload,
        gate: &gate,
        meter,
        caller: "email_responder.screening",
        stop: &stop,
        timeout: SCREENING_TIMEOUT,
    });
    match verdict {
        ScreeningOutcome::Safe => {}
        ScreeningOutcome::Unsafe => {
            return fail_closed_and_alert(
                &fail_closed_ctx,
                raw,
                Some(&sanitized.from),
                "screening_flagged_unsafe",
            );
        }
        ScreeningOutcome::Unsettled(_) => {
            return fail_closed_and_alert(
                &fail_closed_ctx,
                raw,
                Some(&sanitized.from),
                "screening_unavailable",
            );
        }
    }

    // 4. Verify jailed procedures & strict capability ceilings before launching any container.
    let author_proc_id = responder
        .effective_procedure()
        .map_err(|e| format!("invalid authoring procedure id: {e}"))?;
    let (_, author_jail) = resolve_jailed_procedure(home, &company.name, &author_proc_id)
        .map_err(|e| format!("authoring procedure unavailable: {e}"))?;
    verify_author_jail_ceiling(&author_jail)?;

    let reviewer_proc_id = if responder.review {
        let rev_id = responder
            .effective_reviewer_procedure()
            .map_err(|e| format!("invalid reviewing procedure id: {e}"))?;
        let (_, rev_jail) = resolve_jailed_procedure(home, &company.name, &rev_id)
            .map_err(|e| format!("reviewing procedure unavailable: {e}"))?;
        verify_reviewer_jail_ceiling(&rev_jail)?;
        Some(rev_id)
    } else {
        None
    };

    // 5. Resolve canonical public company email answering baseline (`ReadAccess::PublicOnly`).
    let baseline = load_public_email_baseline(home, env, &company.name)?;

    let runtime = JailedRuntime::new(home.clone(), env.clone())
        .with_driver(Arc::clone(&deps.driver))
        .with_mcp_executor(Arc::clone(&deps.jail_mcp_executor))
        .with_meter(meter.clone())
        .with_clock(Arc::clone(&deps.clock));

    // Never promote an untrusted external email sender to verified customer identity.
    let principal_id = format!("mail:{}:{}", responder.key, sanitized.id);
    let author_admission = TurnAdmission::visitor(company.name.clone(), principal_id.clone());
    let author_conv = runtime
        .open_conversation(&author_admission, &author_proc_id)
        .map_err(|e| format!("failed to open jailed email authoring conversation: {e}"))?;

    let initial_input = format_author_turn_input(&responder.mailbox, &sanitized, &baseline);
    let draft_turn = runtime
        .run_turn(
            &author_admission,
            &author_conv,
            &format!("mail-draft-1:{}", sanitized.id),
            &initial_input,
            deps.activity_sink.as_ref(),
        )
        .map_err(|e| format!("jailed email authoring turn failed: {e}"))?;

    let mut current_draft = draft_turn.submitted_draft.map(|d| d.body).ok_or_else(|| {
        format!("jailed authoring turn completed without invoking `{EMAIL_DRAFT_TOOL}`")
    })?;

    // 6. Optional bounded review loop (`UC-IMA2`):
    //    1st review -> (if findings) 1 rewrite -> 2nd review -> STOP.
    let mut review_rounds: u32 = 0;
    let mut rewrites: u32 = 0;
    let mut unresolved_findings: Vec<String> = Vec::new();
    let mut reviewer_conv_id: Option<String> = None;

    if let Some(rev_proc_id) = reviewer_proc_id {
        let reviewer_admission =
            TurnAdmission::visitor(company.name.clone(), format!("mail-review:{principal_id}"));
        let reviewer_conv = runtime
            .open_conversation(&reviewer_admission, &rev_proc_id)
            .map_err(|e| format!("failed to open jailed email reviewer conversation: {e}"))?;
        reviewer_conv_id = Some(reviewer_conv.0.clone());

        // Assessment 1
        review_rounds = 1;
        let review_1_input = format_reviewer_turn_input(
            &responder.mailbox,
            &sanitized,
            &current_draft,
            1,
            &baseline,
        );
        let review_1 = runtime
            .run_turn(
                &reviewer_admission,
                &reviewer_conv,
                &format!("mail-review-1:{}", sanitized.id),
                &review_1_input,
                deps.activity_sink.as_ref(),
            )
            .map_err(|e| format!("jailed email review round 1 failed: {e}"))?;
        let verdict_1 = review_1.review_verdict.ok_or_else(|| {
            format!(
                "jailed reviewer round 1 completed without invoking `{EMAIL_REVIEW_VERDICT_TOOL}`"
            )
        })?;

        if verdict_1.verdict == ReviewVerdictKind::Findings {
            // Single rewrite turn in authoring conversation
            rewrites = 1;
            let rewrite_input = format_rewrite_turn_input(&verdict_1.findings);
            let rewrite_turn = runtime
                .run_turn(
                    &author_admission,
                    &author_conv,
                    &format!("mail-rewrite-1:{}", sanitized.id),
                    &rewrite_input,
                    deps.activity_sink.as_ref(),
                )
                .map_err(|e| format!("jailed email rewrite turn failed: {e}"))?;
            current_draft = rewrite_turn
                .submitted_draft
                .map(|d| d.body)
                .ok_or_else(|| {
                    format!("jailed rewrite turn completed without invoking `{EMAIL_DRAFT_TOOL}`")
                })?;

            // Assessment 2 (terminal — never a 2nd rewrite or 3rd review)
            review_rounds = 2;
            let review_2_input = format_reviewer_turn_input(
                &responder.mailbox,
                &sanitized,
                &current_draft,
                2,
                &baseline,
            );
            let review_2 = runtime
                .run_turn(
                    &reviewer_admission,
                    &reviewer_conv,
                    &format!("mail-review-2:{}", sanitized.id),
                    &review_2_input,
                    deps.activity_sink.as_ref(),
                )
                .map_err(|e| format!("jailed email review round 2 failed: {e}"))?;
            let verdict_2 = review_2.review_verdict.ok_or_else(|| {
                format!(
                    "jailed reviewer round 2 completed without invoking `{EMAIL_REVIEW_VERDICT_TOOL}`"
                )
            })?;
            if verdict_2.verdict == ReviewVerdictKind::Findings {
                unresolved_findings = verdict_2.findings;
            }
        }
    }

    // 7. Deterministic out-of-jail host MCP draft materialization (guest-bound
    //    mailbox, recipient, thread, reply-to, and subject).
    let draft_key = idempotency_key(
        &company.name,
        responder.key.as_str(),
        &responder.mailbox,
        &sanitized.id,
        "draft",
    );
    let reply_subject = sanitized.reply_subject();
    let draft_id = deps.mailbox_mcp.create_reply_draft(
        home,
        &company.name,
        responder,
        &CreateDraftRequest {
            mailbox: &responder.mailbox,
            thread_id: &sanitized.thread_id,
            in_reply_to: &sanitized.id,
            to: &sanitized.from,
            subject: &reply_subject,
            body: &current_draft,
            idempotency_key: &draft_key,
        },
        meter,
    )?;

    record_email_drafted(
        &helpdesk,
        &RecordDraftedEmail {
            company: &company.name,
            responder_key: responder.key.as_str(),
            mailbox: &responder.mailbox,
            provider_message_id: &sanitized.id,
            thread_id: &sanitized.thread_id,
            sender_email: &sanitized.from,
            received_at: sanitized.received_at.as_deref(),
            draft_id: &draft_id,
            author_conversation_id: author_conv.as_str(),
            reviewer_conversation_id: reviewer_conv_id.as_deref(),
            review_rounds,
            unresolved_findings: &unresolved_findings,
            now: (deps.clock)(),
        },
    )
    .map_err(|e| format!("failed to record materialized email draft receipt: {e}"))?;

    // 8. Unconditional hard delivery switch (`UC-IMA3`):
    //    Revalidate committed authority immediately before sending; send
    //    deterministically outside the jail independently of review findings.
    let mut sent = false;
    if responder.mode == EmailResponderMode::Send
        && committed_send_still_authorized(
            home,
            &company.name,
            responder.key.as_str(),
            &responder.mailbox,
        )?
    {
        let send_key = idempotency_key(
            &company.name,
            responder.key.as_str(),
            &responder.mailbox,
            &sanitized.id,
            "send",
        );
        deps.mailbox_mcp.send_draft(
            home,
            &company.name,
            responder,
            &SendDraftRequest {
                mailbox: &responder.mailbox,
                draft_id: &draft_id,
                thread_id: &sanitized.thread_id,
                idempotency_key: &send_key,
            },
            meter,
        )?;
        record_email_sent(
            &helpdesk,
            &company.name,
            responder.key.as_str(),
            &responder.mailbox,
            &sanitized.id,
            (deps.clock)(),
        )
        .map_err(|e| format!("failed to record email send receipt: {e}"))?;
        sent = true;
    }

    // Surface unresolved 2nd-review findings to staff without overriding delivery.
    if !unresolved_findings.is_empty() {
        let alert = StaffAlert {
            company: company.name.to_string(),
            responder_key: responder.key.to_string(),
            mailbox: responder.mailbox.clone(),
            provider_message_id: sanitized.id.clone(),
            thread_id: sanitized.thread_id.clone(),
            sender_email: Some(sanitized.from.clone()),
            received_at: sanitized.received_at.clone(),
            kind: StaffAlertKind::UnresolvedReviewFindings {
                findings_count: unresolved_findings.len(),
                sent_by_hard_switch: sent,
            },
        };
        let alert_ctx = AlertDeliveryContext {
            home,
            env,
            company,
            responder,
            meter,
            now: (deps.clock)(),
        };
        if let Err(err) = deps.alerts.notify(&alert_ctx, &alert) {
            tracing::warn!(
                target: "instrukt_company",
                event = "email_responder_unresolved_findings_alert_failed",
                company = %company.name,
                responder = %responder.key,
                error = %err,
                "failed to notify staff of unresolved email review findings"
            );
        }
    }

    if sent {
        Ok(ProcessedEmailOutcome::Sent {
            draft_id,
            review_rounds,
            rewrites,
            unresolved_findings,
        })
    } else {
        Ok(ProcessedEmailOutcome::Drafted {
            draft_id,
            review_rounds,
            rewrites,
            unresolved_findings,
        })
    }
}

/// Sweeps one enabled company responder once via its declared mailbox MCP `list` tool.
pub fn sweep_company_responder(
    home: &Home,
    env: &Env,
    company: &AdmittedCompany,
    responder: &EmailResponderConfig,
    deps: &EmailResponderDeps,
    meter: &CallMeter,
) -> Result<Vec<ProcessedEmailOutcome>, String> {
    if !responder.enabled {
        return Ok(Vec::new());
    }
    let helpdesk = HelpdeskStore::new(home);
    let cursor = load_email_responder_cursor(&helpdesk, &company.name, responder.key.as_str())
        .map_err(|e| format!("failed to load email responder cursor: {e}"))?;
    let page =
        deps.mailbox_mcp
            .list_messages(home, &company.name, responder, cursor.as_deref(), meter)?;
    let mut outcomes = Vec::with_capacity(page.messages.len());
    let mut all_ok = true;
    for msg in &page.messages {
        match process_inbound_message(home, env, company, responder, msg, deps, meter) {
            Ok(outcome) => outcomes.push(outcome),
            Err(err) => {
                all_ok = false;
                tracing::warn!(
                    target: "instrukt_company",
                    event = "email_responder_message_failed",
                    company = %company.name,
                    responder = %responder.key,
                    message_id = %msg.id,
                    error = %err,
                    "inbound email responder message processing failed"
                );
            }
        }
    }
    if all_ok && let Some(next_cursor) = page.next_cursor.as_deref() {
        save_email_responder_cursor(
            &helpdesk,
            &company.name,
            responder.key.as_str(),
            next_cursor,
            (deps.clock)(),
        )
        .map_err(|e| format!("failed to persist email responder cursor: {e}"))?;
    }
    Ok(outcomes)
}

/// Sweeps every enabled responder across every admitted company on this host.
pub fn sweep_admitted(
    home: &Home,
    env: &Env,
    admitted: &Admitted,
    deps: &EmailResponderDeps,
    meter: &CallMeter,
) -> Result<(), String> {
    for company in admitted.companies() {
        for responder in &company.email_responders {
            if !responder.enabled {
                continue;
            }
            if let Err(err) = sweep_company_responder(home, env, company, responder, deps, meter) {
                tracing::warn!(
                    target: "instrukt_company",
                    event = "email_responder_sweep_company_failed",
                    company = %company.name,
                    responder = %responder.key,
                    error = %err,
                    "inbound email responder sweep failed for company"
                );
            }
        }
    }
    Ok(())
}
