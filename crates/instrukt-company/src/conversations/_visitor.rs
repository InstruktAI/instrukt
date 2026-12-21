//! Channel-neutral public visitor assistance flow
//! (`project/instrukt/spec/feature/company/visitor-assistance`, `UC-VA1`–`UC-VA6`).
//!
//! Strict separation invariants:
//! - Handles every `admit: public_visitors` connector message without ever
//!   touching unjailed `company-agent` sessions, `RuntimeAdapter`, or
//!   `state/instrukt.db` conversation bindings.
//! - Zero AI tokens before email verification, during active hand-over, once
//!   the per-person UTC daily cap is reached, or when any prerequisite is
//!   missing/invalid (fail-closed).
//! - All durable visitor state lives exclusively in `state/helpdesk.db`.

use std::collections::BTreeMap;
use std::sync::Arc;

use instrukt_connector::{
    AnswerDisposition, Attachment, Incoming, RequestContext, TargetKind, TargetSpec,
};
use instrukt_core::config::{
    Admitted, AdmittedCompany, Configuration, ConnectorAdmit, DEFAULT_PUBLIC_HELPDESK_PROCEDURE,
    EmailAdmission, Env, HelpdeskConfig, HelpdeskCustomerLookupConfig, HelpdeskHandoverConfig,
    INTERNAL_HANDOVER_CONNECTOR_KINDS,
};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_outside::CallMeter;
use instrukt_runner::jailed::{
    ActivitySink, CompanyMcpToolExecutor, ContainerDriver, ConversationId, DailyCapDecision,
    DockerContainerDriver, HelpdeskChannelRecord, HelpdeskStore, JailedRuntime, McpToolCallRequest,
    McpToolExecutor, MintVerificationOutcome, NullActivitySink, OpeningTurnStatus, TurnAdmission,
    VisitorChannelInput, VisitorChannelState, claim_processed_message, extract_email_address,
    is_verified_link_active, is_verified_link_active_for_sender, link_jailed_conversation,
    load_channel, load_channel_by_ref, mark_handed_over, mark_opening_turn_completed,
    mint_verification_token, record_human_waiting, record_initial_greeting, release_daily_turn,
    resolve_jailed_procedure, revoke_verification_challenge, save_customer_context,
    try_reserve_daily_turn, unclaim_processed_message,
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::RegisteredKind;
use crate::connector_host::Connectors;
use crate::mail::{MailBody, MailContext, MailRequest};

use super::_attachments::{compose_member_body, prepare_attachments};
use super::_binding::{ValidatedIncoming, provider_conversation};
use super::_intake::VisitorTrigger;
use super::_outbound::{
    ConnectorKinds, open_company_connector, post_direct_pieces_detailed, split,
};
use super::_store::TurnKey;
use super::_transcribe::Transcriber;
use super::{ConversationError, LOG_TARGET};

/// Calm, non-disclosing notice returned to external visitors when any public
/// visitor assistance prerequisite is missing or invalid (`UC-VA6`).
pub const VISITOR_UNAVAILABLE_NOTICE: &str =
    "Our automated help desk is temporarily unavailable right now. Please try again later.";

/// Fixed notice returned when a verified visitor reaches the company's UTC
/// daily automated message cap (`UC-VA4`).
pub const DAILY_CAP_REACHED_NOTICE: &str = "You have reached today's limit for automated assistance. A human team member can still help you, or you can continue again tomorrow.";

/// Fixed notice returned when verification-email sends are throttled.
pub const VERIFICATION_THROTTLED_NOTICE: &str = "Please wait a moment before requesting another verification link, and check your inbox (including spam) for the link already sent.";

/// Fixed notice returned after sending a verification email (`UC-VA2`).
pub const VERIFICATION_EMAIL_SENT_NOTICE: &str =
    "Please check your email and click the verification link to get started.";

/// Injectable runtime dependencies for public visitor assistance (production
/// defaults to real Docker + real company MCP executor + WebPKI SMTP; tests
/// may inject a fake container driver, fake MCP executor, custom verification
/// base URL, or loopback SMTP CA).
#[derive(Clone)]
pub struct VisitorRuntimeDeps {
    pub driver: Arc<dyn ContainerDriver>,
    pub mcp_executor: Arc<dyn McpToolExecutor>,
    pub activity_sink: Arc<dyn ActivitySink>,
    pub meter: CallMeter,
    pub extra_smtp_root_ca_der: Option<Arc<Vec<u8>>>,
    pub verification_base_url_override: Option<String>,
}

impl Default for VisitorRuntimeDeps {
    fn default() -> Self {
        Self {
            driver: Arc::new(DockerContainerDriver::default()),
            mcp_executor: Arc::new(CompanyMcpToolExecutor),
            activity_sink: Arc::new(NullActivitySink),
            meter: CallMeter::new(),
            extra_smtp_root_ca_der: None,
            verification_base_url_override: None,
        }
    }
}

/// Validated public-visitor prerequisites ready for execution on one connector.
#[derive(Debug, Clone)]
pub struct ReadyVisitorPrerequisites {
    pub procedure_id: SnippetId,
    pub helpdesk: HelpdeskConfig,
}

/// Evaluates all fail-closed prerequisites for a `public_visitors` connector
/// (`UC-VA6`) without disclosing any secrets.
pub fn evaluate_visitor_prerequisites(
    home: &Home,
    company: &AdmittedCompany,
    connector_key: &str,
) -> Result<ReadyVisitorPrerequisites, Vec<String>> {
    let mut problems = Vec::new();
    let Some(declared) = company.connectors.iter().find(|c| c.key == connector_key) else {
        return Err(vec![format!(
            "connector `{connector_key}` is not declared for company `{}`",
            company.name
        )]);
    };
    if declared.admit != ConnectorAdmit::PublicVisitors {
        return Err(vec![format!(
            "connector `{connector_key}` does not declare `admit: public_visitors`"
        )]);
    }
    if company.jailed_runtime.is_none() {
        if company.jailed_runtime_findings.is_empty() {
            problems.push("missing `jailed_runtime` configuration in company.yaml".into());
        } else {
            for f in &company.jailed_runtime_findings {
                problems.push(format!("{}: {}", f.key, f.message));
            }
        }
    }
    match &company.email {
        EmailAdmission::Admitted(_) => {}
        EmailAdmission::Unconfigured => {
            problems.push("missing outbound `email` configuration in company.yaml".into());
        }
        EmailAdmission::Withheld(findings) => {
            for f in findings {
                problems.push(format!("{}: {}", f.key, f.message));
            }
        }
    }
    if !company.helpdesk_findings.is_empty() {
        for f in &company.helpdesk_findings {
            problems.push(format!("{}: {}", f.key, f.message));
        }
    }
    if let Some(conn_findings) = company.visitor_findings.get(connector_key) {
        for f in conn_findings {
            if !problems.iter().any(|p| p.contains(&f.message)) {
                problems.push(format!("{}: {}", f.key, f.message));
            }
        }
    }

    let proc_id = declared
        .procedure
        .clone()
        .or_else(|| company.helpdesk.procedure.clone())
        .or_else(|| SnippetId::parse(DEFAULT_PUBLIC_HELPDESK_PROCEDURE).ok())
        .ok_or_else(|| vec!["invalid default public help-desk procedure id".to_owned()])?;

    if let Err(err) = resolve_jailed_procedure(home, &company.name, &proc_id) {
        problems.push(err.to_string());
    }

    if problems.is_empty() {
        Ok(ReadyVisitorPrerequisites {
            procedure_id: proc_id,
            helpdesk: company.helpdesk.clone(),
        })
    } else {
        Err(problems)
    }
}

/// Reply-context envelope stored in `helpdesk_channels.reply_context_json` so
/// async verification triggers and `instrukt helpdesk reply` can address the
/// exact provider conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredReplyContext {
    provider_conversation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reply_reference: Option<String>,
}

fn encode_reply_context(validated: &ValidatedIncoming, incoming: &Incoming) -> Option<String> {
    serde_json::to_string(&StoredReplyContext {
        provider_conversation: validated.provider_conversation.clone(),
        registration: validated.registration.clone(),
        reply_reference: incoming.reply_reference.clone(),
    })
    .ok()
}

fn format_greeting(company: &ProjectSlug, helpdesk: &HelpdeskConfig) -> String {
    let assistant = helpdesk
        .assistant_name
        .as_deref()
        .unwrap_or(company.as_str());
    format!(
        "Hello! I am the office assistant of {assistant}. If you give me your email address, I can help you right away — or let me know if you'd rather speak with a human first."
    )
}

fn format_owner_notified(helpdesk: &HelpdeskConfig) -> String {
    let owner = helpdesk.owner_name.as_deref().unwrap_or("our team");
    format!("Hold on — {owner} has been notified and will answer soon.")
}

fn resolve_verification_base_url(admitted: &Admitted, deps: &VisitorRuntimeDeps) -> Option<String> {
    if let Some(override_url) = deps.verification_base_url_override.as_deref() {
        return Some(override_url.trim_end_matches('/').to_owned());
    }
    let from_ingress = admitted
        .global()
        .ingress()
        .ok()
        .and_then(|ingress| ingress.url);
    let raw = from_ingress.or_else(|| {
        admitted
            .global()
            .get(Some("ingress.url"), &Env::default())
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
    })?;
    instrukt_core::config::https_ingress_url_admitted(&raw)
        .then(|| raw.trim_end_matches('/').to_owned())
}

/// Execution context for one public visitor delivery inside `ConversationHandler`.
pub(super) struct PublicVisitorContext<'a> {
    pub home: &'a Home,
    pub env: &'a Env,
    pub admitted: &'a Admitted,
    pub company: &'a AdmittedCompany,
    pub connectors: &'a dyn Connectors,
    pub transcriber: &'a dyn Transcriber,
    pub deps: &'a VisitorRuntimeDeps,
    pub validated: &'a ValidatedIncoming,
    pub incoming: &'a Incoming,
    pub trigger: Option<&'a VisitorTrigger>,
    pub now: Timestamp,
}

async fn post_visitor_reply(
    connector: &dyn instrukt_connector::Connector,
    validated: &ValidatedIncoming,
    text: &str,
) -> Result<(), String> {
    let parts = split(text, connector.limits().message_chars);
    for part in &parts {
        if let Err(err) = connector
            .answer(
                &validated.provider_conversation,
                part,
                None,
                validated.request_context(),
            )
            .await
        {
            if matches!(
                err.disposition,
                AnswerDisposition::ReplyWindowExpired | AnswerDisposition::ChannelClosed
            ) {
                tracing::warn!(
                    target: LOG_TARGET,
                    event = "public_visitor_reply_window_closed",
                    conversation = %validated.storage_conversation,
                    disposition = ?err.disposition,
                    error = %err,
                    "automated public visitor reply could not be delivered because channel or reply window is closed; settling without retry"
                );
                return Ok(());
            }
            return Err(err.to_string());
        }
    }
    Ok(())
}

/// Processes one inbound message or verification-completed trigger on a
/// `public_visitors` connector. Returns `Ok(())` when settled, or `Err` on
/// transient connector transport failures that should be retried.
pub(super) async fn process_public_visitor_message(
    ctx: PublicVisitorContext<'_>,
) -> Result<(), String> {
    let connector = ctx
        .connectors
        .open(ctx.admitted, &ctx.company.name, &ctx.incoming.connector)
        .map_err(|e| e.to_string())?;

    // 1. Strict fail-closed prerequisite gate (`UC-VA6`): zero unjailed
    //    sessions and zero AI turns when any prerequisite is missing/invalid.
    let ready = match evaluate_visitor_prerequisites(ctx.home, ctx.company, &ctx.incoming.connector)
    {
        Ok(ready) => ready,
        Err(problems) => {
            tracing::warn!(
                target: LOG_TARGET,
                event = "public_visitor_prerequisites_failed",
                company = %ctx.company.name,
                connector = %ctx.incoming.connector,
                conversation = %ctx.incoming.conversation,
                message = %ctx.incoming.message,
                item = "visitor_prerequisites",
                problems = %problems.join("; "),
                "refusing public visitor traffic fail-closed due to missing or invalid prerequisites"
            );
            let _ = post_visitor_reply(
                connector.as_ref(),
                ctx.validated,
                VISITOR_UNAVAILABLE_NOTICE,
            )
            .await;
            return Ok(());
        }
    };

    let helpdesk_store = HelpdeskStore::new(ctx.home);
    let reply_context_json = encode_reply_context(ctx.validated, ctx.incoming);
    let channel_input = VisitorChannelInput {
        company: &ctx.company.name,
        connector: &ctx.incoming.connector,
        conversation: &ctx.incoming.conversation,
        sender_id: &ctx.incoming.sender,
        sender_display: ctx.incoming.sender_display.as_deref(),
        reply_context_json: reply_context_json.as_deref(),
    };

    // 2. Trusted verification-completed trigger (published by `/hooks/inbound/helpdesk/verify/<token>`
    //    or directly by `website-chat-widget`).
    if let Some(VisitorTrigger::VerificationCompleted { .. }) = ctx.trigger {
        return run_pending_opening_turn(&ctx, &ready, &helpdesk_store, connector.as_ref())
            .await
            .map(|_| ());
    }

    // 3. Idempotent deduplication of normal inbound visitor messages.
    let claimed = claim_processed_message(
        &helpdesk_store,
        &ctx.company.name,
        &ctx.incoming.connector,
        &ctx.incoming.conversation,
        &ctx.incoming.message,
        ctx.now,
    )
    .map_err(|e| e.to_string())?;
    if !claimed {
        return Ok(());
    }

    let result = process_claimed_visitor_message(
        &ctx,
        &ready,
        &helpdesk_store,
        &channel_input,
        connector.as_ref(),
    )
    .await;

    if result.is_err() {
        let _ = unclaim_processed_message(
            &helpdesk_store,
            &ctx.company.name,
            &ctx.incoming.connector,
            &ctx.incoming.conversation,
            &ctx.incoming.message,
        );
    }
    result
}

async fn process_claimed_visitor_message(
    ctx: &PublicVisitorContext<'_>,
    ready: &ReadyVisitorPrerequisites,
    helpdesk_store: &HelpdeskStore,
    channel_input: &VisitorChannelInput<'_>,
    connector: &dyn instrukt_connector::Connector,
) -> Result<(), String> {
    let existing = load_channel(
        helpdesk_store,
        &ctx.company.name,
        &ctx.incoming.connector,
        &ctx.incoming.conversation,
        &ctx.incoming.sender,
    )
    .map_err(|e| e.to_string())?;

    // Check active verified status strictly for `(company, connector, conversation, sender)`
    // respecting independent `verified_links` retention (`UC-VA2`, `UC-VA3`).
    let active_verified = existing.as_ref().filter(|ch| {
        is_verified_link_active_for_sender(
            ch,
            &ctx.incoming.sender,
            ready.helpdesk.retention,
            ctx.now,
        )
    });

    if let Some(channel) = active_verified {
        let mut active_channel = channel.clone();
        // If a verification click completed moments before this follow-up
        // message arrived and its opening turn hasn't run yet, run it first
        // and reload the refreshed channel (preserving its new
        // `jailed_conversation_id`, `customer_id`, and `handed_over` state).
        // If the opening turn fails with a handled unavailability notice, stop
        // here so we never mark it completed or post a duplicate notice for
        // the same inbound message.
        if active_channel.opening_turn_status == OpeningTurnStatus::Pending {
            match run_pending_opening_turn(ctx, ready, helpdesk_store, connector).await? {
                VerifiedTurnOutcome::Completed => {
                    if let Ok(Some(refreshed)) = load_channel(
                        helpdesk_store,
                        &ctx.company.name,
                        &ctx.incoming.connector,
                        &ctx.incoming.conversation,
                        &ctx.incoming.sender,
                    ) {
                        active_channel = refreshed;
                    }
                }
                VerifiedTurnOutcome::Unavailable => return Ok(()),
            }
        }

        if active_channel.state == VisitorChannelState::HandedOver {
            return handle_handed_over_followup(
                ctx,
                ready,
                helpdesk_store,
                channel_input,
                &active_channel,
            )
            .await;
        }

        // Verified visitor turn (`UC-VA3` / `UC-VA4` / `UC-VA5`).
        return run_verified_visitor_turn(
            ctx,
            ready,
            helpdesk_store,
            &active_channel,
            VerifiedTurnInput {
                request_id: &ctx.incoming.message,
                input_text: &ctx.incoming.text,
                attachments: &ctx.incoming.attachments,
                emit_typing: true,
            },
            connector,
        )
        .await
        .map(|_| ());
    }

    // Unverified conversation (`UC-VA1` / `UC-VA2`): strictly zero AI turns.
    if let Some(email) = extract_email_address(&ctx.incoming.text) {
        let Some(base_url) = resolve_verification_base_url(ctx.admitted, ctx.deps) else {
            tracing::warn!(
                target: LOG_TARGET,
                event = "public_visitor_missing_ingress_url",
                company = %ctx.company.name,
                connector = %ctx.incoming.connector,
                conversation = %ctx.incoming.conversation,
                message = %ctx.incoming.message,
                item = "ingress.url",
                "cannot mint verification link because global https ingress.url is not configured"
            );
            post_visitor_reply(connector, ctx.validated, VISITOR_UNAVAILABLE_NOTICE).await?;
            return Ok(());
        };
        let mint = mint_verification_token(
            helpdesk_store,
            channel_input,
            &email,
            ready.helpdesk.verification_ttl,
            ctx.now,
        )
        .map_err(|e| e.to_string())?;
        match mint {
            MintVerificationOutcome::Throttled => {
                post_visitor_reply(connector, ctx.validated, VERIFICATION_THROTTLED_NOTICE).await?;
                return Ok(());
            }
            MintVerificationOutcome::Issued(challenge) => {
                let verification_url = format!(
                    "{base_url}{}{}",
                    instrukt_runner::webhooks::HELPDESK_VERIFY_PREFIX,
                    challenge.raw_token
                );
                let mut vars = BTreeMap::new();
                vars.insert(
                    "company_name".into(),
                    Value::String(
                        ready
                            .helpdesk
                            .assistant_name
                            .clone()
                            .unwrap_or_else(|| ctx.company.name.to_string()),
                    ),
                );
                vars.insert("verification_url".into(), Value::String(verification_url));
                let mut mail_ctx = MailContext::new(&ctx.deps.meter, "help_desk_flow");
                if let Some(ca) = ctx.deps.extra_smtp_root_ca_der.as_deref() {
                    mail_ctx = mail_ctx.with_extra_root_ca_der(ca.as_slice());
                }
                let mail_req = MailRequest {
                    to: challenge.email.clone(),
                    body: MailBody::Template {
                        name: "verification".into(),
                        variables: vars,
                        subject_override: None,
                    },
                };
                match crate::mail::send(ctx.company, &mail_req, &mail_ctx).await {
                    Ok(_) => {
                        post_visitor_reply(
                            connector,
                            ctx.validated,
                            VERIFICATION_EMAIL_SENT_NOTICE,
                        )
                        .await?;
                        return Ok(());
                    }
                    Err(err) => {
                        let _ =
                            revoke_verification_challenge(helpdesk_store, &challenge.challenge_id);
                        tracing::warn!(
                            target: LOG_TARGET,
                            event = "public_visitor_verification_mail_failed",
                            company = %ctx.company.name,
                            connector = %ctx.incoming.connector,
                            conversation = %ctx.incoming.conversation,
                            message = %ctx.incoming.message,
                            item = "verification_email",
                            challenge_id = %challenge.challenge_id,
                            error = %err,
                            "failed to send email-wall verification message"
                        );
                        post_visitor_reply(connector, ctx.validated, VISITOR_UNAVAILABLE_NOTICE)
                            .await?;
                        return Ok(());
                    }
                }
            }
        }
    }

    // No valid email address in the message.
    let is_first_contact = existing.is_none()
        || existing
            .as_ref()
            .is_some_and(|ch| ch.verified_email.is_some()); // expired prior link starts fresh
    if is_first_contact {
        let _ = record_initial_greeting(helpdesk_store, channel_input, &ctx.incoming.text, ctx.now)
            .map_err(|e| e.to_string())?;
        post_visitor_reply(
            connector,
            ctx.validated,
            &format_greeting(&ctx.company.name, &ready.helpdesk),
        )
        .await?;
        return Ok(());
    }

    // Subsequent non-email message from an unverified conversation -> notify owner
    // within quiet cooldown window (`UC-VA1`).
    let waiting = record_human_waiting(
        helpdesk_store,
        channel_input,
        ready.helpdesk.quiet_window,
        false,
        ctx.now,
    )
    .map_err(|e| e.to_string())?;

    if waiting.should_notify_owner {
        let summary = build_owner_alert_text(
            &ctx.company.name,
            &ctx.incoming.connector,
            existing
                .as_ref()
                .map(|c| c.channel_ref.as_str())
                .unwrap_or(&ctx.incoming.conversation),
            None,
            None,
            Some("Visitor requested human assistance before email verification"),
            &ctx.incoming.text,
        );
        if let Err(err) = notify_company_owner(ctx, &ready.helpdesk, &summary).await {
            tracing::warn!(
                target: LOG_TARGET,
                event = "public_visitor_owner_notify_failed",
                company = %ctx.company.name,
                connector = %ctx.incoming.connector,
                conversation = %ctx.incoming.conversation,
                message = %ctx.incoming.message,
                item = "owner_notification",
                error = %err,
                "failed to notify company owner for pre-verification human request"
            );
        }
    }
    if waiting.should_reply_visitor {
        post_visitor_reply(
            connector,
            ctx.validated,
            &format_owner_notified(&ready.helpdesk),
        )
        .await?;
    }
    Ok(())
}

async fn handle_handed_over_followup(
    ctx: &PublicVisitorContext<'_>,
    ready: &ReadyVisitorPrerequisites,
    helpdesk_store: &HelpdeskStore,
    channel_input: &VisitorChannelInput<'_>,
    channel: &HelpdeskChannelRecord,
) -> Result<(), String> {
    let waiting = record_human_waiting(
        helpdesk_store,
        channel_input,
        ready.helpdesk.quiet_window,
        true,
        ctx.now,
    )
    .map_err(|e| e.to_string())?;

    if waiting.should_notify_owner {
        let summary = build_owner_alert_text(
            &ctx.company.name,
            &channel.connector,
            &channel.channel_ref,
            channel.verified_email.as_deref(),
            channel
                .customer_summary
                .as_deref()
                .or(channel.customer_id.as_deref()),
            Some("Follow-up message while conversation is handed over to a human"),
            &ctx.incoming.text,
        );
        if let Err(err) = notify_company_owner(ctx, &ready.helpdesk, &summary).await {
            tracing::warn!(
                target: LOG_TARGET,
                event = "public_visitor_handover_followup_notify_failed",
                company = %ctx.company.name,
                connector = %ctx.incoming.connector,
                conversation = %ctx.incoming.conversation,
                message = %ctx.incoming.message,
                channel_ref = %channel.channel_ref,
                item = "owner_notification",
                error = %err,
                "failed to notify company owner for follow-up during hand-over"
            );
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VerifiedTurnOutcome {
    Completed,
    Unavailable,
}

async fn run_pending_opening_turn(
    ctx: &PublicVisitorContext<'_>,
    ready: &ReadyVisitorPrerequisites,
    helpdesk_store: &HelpdeskStore,
    connector: &dyn instrukt_connector::Connector,
) -> Result<VerifiedTurnOutcome, String> {
    let Some(mut channel) = (match ctx.trigger {
        Some(VisitorTrigger::VerificationCompleted { channel_ref, .. }) => {
            load_channel_by_ref(helpdesk_store, &ctx.company.name, channel_ref)
                .map_err(|e| e.to_string())?
        }
        None => load_channel(
            helpdesk_store,
            &ctx.company.name,
            &ctx.incoming.connector,
            &ctx.incoming.conversation,
            &ctx.incoming.sender,
        )
        .map_err(|e| e.to_string())?,
    }) else {
        return Ok(VerifiedTurnOutcome::Completed);
    };
    if channel.opening_turn_status != OpeningTurnStatus::Pending {
        return Ok(VerifiedTurnOutcome::Completed);
    }
    if !is_verified_link_active_for_sender(
        &channel,
        &ctx.incoming.sender,
        ready.helpdesk.retention,
        ctx.now,
    ) {
        return Ok(VerifiedTurnOutcome::Completed);
    }
    let Some(verified_email) = channel.verified_email.clone() else {
        return Ok(VerifiedTurnOutcome::Completed);
    };

    // Optional customer lookup via company MCP server using company service `login`.
    if let Some(lookup_cfg) = ready.helpdesk.customer_lookup.as_ref() {
        let (customer_id, customer_summary) =
            lookup_verified_customer(ctx, lookup_cfg, &verified_email);
        if customer_id.is_some() || customer_summary.is_some() {
            let _ = save_customer_context(
                helpdesk_store,
                &ctx.company.name,
                &channel.channel_ref,
                customer_id.as_deref(),
                customer_summary.as_deref(),
                ctx.now,
            );
            channel.customer_id = customer_id;
            channel.customer_summary = customer_summary;
        }
    }

    let request_id = channel
        .opening_request_id
        .clone()
        .unwrap_or_else(|| format!("opening:{}", channel.channel_ref));
    let prompt = channel
        .pending_opening_text
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or("The visitor has just verified their email address. Welcome them briefly and ask how you can help.");

    let outcome = run_verified_visitor_turn(
        ctx,
        ready,
        helpdesk_store,
        &channel,
        VerifiedTurnInput {
            request_id: &request_id,
            input_text: prompt,
            attachments: &[],
            emit_typing: false,
        },
        connector,
    )
    .await?;

    if outcome == VerifiedTurnOutcome::Completed {
        let _ = mark_opening_turn_completed(
            helpdesk_store,
            &ctx.company.name,
            &channel.channel_ref,
            ctx.now,
        );
    }
    Ok(outcome)
}

struct VerifiedTurnInput<'a> {
    request_id: &'a str,
    input_text: &'a str,
    attachments: &'a [Attachment],
    emit_typing: bool,
}

async fn run_verified_visitor_turn(
    ctx: &PublicVisitorContext<'_>,
    ready: &ReadyVisitorPrerequisites,
    helpdesk_store: &HelpdeskStore,
    channel: &HelpdeskChannelRecord,
    turn: VerifiedTurnInput<'_>,
    connector: &dyn instrukt_connector::Connector,
) -> Result<VerifiedTurnOutcome, String> {
    let VerifiedTurnInput {
        request_id,
        input_text,
        attachments,
        emit_typing,
    } = turn;
    let Some(verified_email) = channel.verified_email.as_deref() else {
        post_visitor_reply(connector, ctx.validated, VISITOR_UNAVAILABLE_NOTICE).await?;
        return Ok(VerifiedTurnOutcome::Unavailable);
    };

    // Atomic cross-channel UTC daily per-person AI turn cap (`UC-VA4`).
    let reservation = try_reserve_daily_turn(
        helpdesk_store,
        &ctx.company.name,
        verified_email,
        ready.helpdesk.daily_message_cap,
        ctx.now,
    )
    .map_err(|e| e.to_string())?;
    if matches!(reservation, DailyCapDecision::LimitReached { .. }) {
        post_visitor_reply(connector, ctx.validated, DAILY_CAP_REACHED_NOTICE).await?;
        return Ok(VerifiedTurnOutcome::Unavailable);
    }

    // Best-effort native typing indicator on admitted live visitor turns
    // (skipped on synthetic verification triggers, refusals, and cap notices).
    if emit_typing && !ctx.incoming.message.trim().is_empty() {
        let place = connector.place(&ctx.validated.provider_conversation, &ctx.incoming.message);
        let _ = connector
            .status(&place, Some("working"), ctx.validated.request_context())
            .await;
    }

    // Post-verification, post-cap attachment preparation: audio attachments
    // transcribe via `llm.transcription` into the jailed turn text; non-audio
    // files emit named notices without fetching bytes because jailed turns
    // carry text only.
    let effective_input_text = if attachments.is_empty() {
        input_text.to_owned()
    } else {
        let turn_key = TurnKey {
            company: &ctx.company.name,
            connector: &ctx.incoming.connector,
            conversation: &ctx.incoming.conversation,
            message: request_id,
        };
        match prepare_attachments(
            connector,
            ctx.transcriber,
            ctx.admitted.llm_transcription(),
            None,
            &turn_key,
            attachments,
            ctx.validated.request_context(),
        )
        .await
        {
            Ok(prepared) => compose_member_body(input_text, &prepared),
            Err(unavailable) => {
                let _ =
                    release_daily_turn(helpdesk_store, &ctx.company.name, verified_email, ctx.now);
                return Err(unavailable.cause);
            }
        }
    };

    let admission = if let Some(cid) = channel.customer_id.as_deref() {
        TurnAdmission::verified_customer(ctx.company.name.clone(), cid, verified_email)
            .with_customer_summary(channel.customer_summary.clone())
    } else {
        TurnAdmission::verified_visitor(
            ctx.company.name.clone(),
            channel.channel_ref.clone(),
            verified_email,
        )
        .with_customer_summary(channel.customer_summary.clone())
    };

    let home = ctx.home.clone();
    let env = ctx.env.clone();
    let driver = Arc::clone(&ctx.deps.driver);
    let mcp_executor = Arc::clone(&ctx.deps.mcp_executor);
    let activity = Arc::clone(&ctx.deps.activity_sink);
    let meter = ctx.deps.meter.clone();
    let now = ctx.now;
    let procedure_id = ready.procedure_id.clone();
    let existing_jailed_id = channel.jailed_conversation_id.clone();
    let company_slug = ctx.company.name.clone();
    let channel_ref_owned = channel.channel_ref.clone();
    let req_id = request_id.to_owned();
    let text = effective_input_text.clone();

    let turn_result = tokio::task::spawn_blocking(move || {
        let runtime = JailedRuntime::new(home.clone(), env)
            .with_driver(driver)
            .with_mcp_executor(mcp_executor)
            .with_meter(meter)
            .with_clock(Arc::new(move || now));
        let helpdesk = HelpdeskStore::new(&home);
        let conv_id = match existing_jailed_id {
            Some(existing) => {
                // Verify the linked conversation still exists (history pruning
                // may have removed an old conversation while the verified link
                // remained active); reopen seamlessly if absent.
                match runtime.history(&company_slug, &ConversationId(existing.clone())) {
                    Ok(_) => ConversationId(existing),
                    Err(_) => {
                        let created = runtime.open_conversation(&admission, &procedure_id)?;
                        let _ = link_jailed_conversation(
                            &helpdesk,
                            &company_slug,
                            &channel_ref_owned,
                            created.as_str(),
                            now,
                        );
                        created
                    }
                }
            }
            None => {
                let created = runtime.open_conversation(&admission, &procedure_id)?;
                let _ = link_jailed_conversation(
                    &helpdesk,
                    &company_slug,
                    &channel_ref_owned,
                    created.as_str(),
                    now,
                );
                created
            }
        };
        runtime.run_turn(&admission, &conv_id, &req_id, &text, activity.as_ref())
    })
    .await
    .map_err(|e| format!("jailed turn task panicked: {e}"))?;

    match turn_result {
        Ok(outcome) => {
            if let Some(handover) = outcome.handover.as_ref() {
                let should_notify = mark_handed_over(
                    helpdesk_store,
                    &ctx.company.name,
                    &channel.channel_ref,
                    &outcome.turn_id,
                    handover.reason.as_deref(),
                    ctx.now,
                )
                .unwrap_or(false);
                if should_notify {
                    let summary = build_owner_alert_text(
                        &ctx.company.name,
                        &channel.connector,
                        &channel.channel_ref,
                        Some(verified_email),
                        channel
                            .customer_summary
                            .as_deref()
                            .or(channel.customer_id.as_deref()),
                        handover.reason.as_deref(),
                        input_text,
                    );
                    if let Err(err) = notify_company_owner(ctx, &ready.helpdesk, &summary).await {
                        tracing::warn!(
                            target: LOG_TARGET,
                            event = "public_visitor_handover_notify_failed",
                            company = %ctx.company.name,
                            connector = %ctx.incoming.connector,
                            conversation = %ctx.incoming.conversation,
                            message = %request_id,
                            channel_ref = %channel.channel_ref,
                            item = "owner_notification",
                            error = %err,
                            "failed to notify company owner after jailed hand_over"
                        );
                    }
                }
            }
            post_visitor_reply(connector, ctx.validated, &outcome.reply_text).await?;
            Ok(VerifiedTurnOutcome::Completed)
        }
        Err(err) => {
            let _ = release_daily_turn(helpdesk_store, &ctx.company.name, verified_email, ctx.now);
            tracing::warn!(
                target: LOG_TARGET,
                event = "public_visitor_jailed_turn_failed",
                company = %ctx.company.name,
                connector = %ctx.incoming.connector,
                conversation = %ctx.incoming.conversation,
                message = %request_id,
                channel_ref = %channel.channel_ref,
                item = %ready.procedure_id,
                error = %err,
                "jailed help-desk turn failed; returning non-disclosing notice"
            );
            post_visitor_reply(connector, ctx.validated, VISITOR_UNAVAILABLE_NOTICE).await?;
            Ok(VerifiedTurnOutcome::Unavailable)
        }
    }
}

fn lookup_verified_customer(
    ctx: &PublicVisitorContext<'_>,
    lookup: &HelpdeskCustomerLookupConfig,
    verified_email: &str,
) -> (Option<String>, Option<String>) {
    let mut args = serde_json::Map::new();
    args.insert(
        lookup.email_arg.clone(),
        Value::String(verified_email.to_owned()),
    );
    let result = ctx
        .deps
        .mcp_executor
        .call_customer_tool(McpToolCallRequest {
            home: ctx.home,
            company: &ctx.company.name,
            server: &lookup.server,
            tool: &lookup.tool,
            arguments: Value::Object(args),
            verified_email: Some(verified_email),
            verified_customer: None,
            meter: Some(&ctx.deps.meter),
        });
    match result {
        Ok(value) => extract_customer_fields(&value),
        Err(err) => {
            let item = format!("{}/{}", lookup.server, lookup.tool);
            tracing::warn!(
                target: LOG_TARGET,
                event = "public_visitor_customer_lookup_failed",
                company = %ctx.company.name,
                connector = %ctx.incoming.connector,
                conversation = %ctx.incoming.conversation,
                message = %ctx.incoming.message,
                item = %item,
                server = %lookup.server,
                tool = %lookup.tool,
                error = %err,
                "optional visitor customer lookup failed; proceeding as verified visitor"
            );
            (None, None)
        }
    }
}

fn extract_customer_fields(value: &Value) -> (Option<String>, Option<String>) {
    let candidate = match value {
        Value::Object(map) => {
            if let Some(inner) = map.get("customer").and_then(Value::as_object) {
                Some(inner)
            } else if let Some(arr) = map.get("customers").and_then(Value::as_array) {
                (arr.len() == 1).then(|| arr[0].as_object()).flatten()
            } else if let Some(arr) = map.get("data").and_then(Value::as_array) {
                (arr.len() == 1).then(|| arr[0].as_object()).flatten()
            } else {
                Some(map)
            }
        }
        Value::Array(arr) if arr.len() == 1 => arr[0].as_object(),
        _ => None,
    };
    let Some(obj) = candidate else {
        return (None, None);
    };
    let id = ["customer_id", "id", "name"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let display = [
        "customer_name",
        "display_name",
        "organization",
        "company",
        "full_name",
    ]
    .iter()
    .find_map(|k| obj.get(*k).and_then(Value::as_str))
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_owned);
    (id, display)
}

fn build_owner_alert_text(
    company: &ProjectSlug,
    connector: &str,
    channel_ref: &str,
    verified_email: Option<&str>,
    customer: Option<&str>,
    reason: Option<&str>,
    latest_message: &str,
) -> String {
    let snippet: String = latest_message
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect();
    let mut lines = vec![
        format!("Help-desk hand-over for company `{company}`"),
        format!("Channel: `{connector}` (ref `{channel_ref}`)"),
    ];
    if let Some(email) = verified_email {
        lines.push(format!("Verified visitor: {email}"));
    } else {
        lines.push("Visitor: unverified".into());
    }
    if let Some(cust) = customer {
        lines.push(format!("Customer: {cust}"));
    }
    if let Some(r) = reason {
        lines.push(format!("Reason: {r}"));
    }
    if !snippet.is_empty() {
        lines.push(format!("Latest message: {snippet}"));
    }
    lines.push(format!(
        "Reply via: `instrukt helpdesk reply --company {company} --channel {channel_ref} --text \"...\"`"
    ));
    lines.join("\n")
}

async fn notify_company_owner(
    ctx: &PublicVisitorContext<'_>,
    helpdesk: &HelpdeskConfig,
    summary: &str,
) -> Result<(), String> {
    match &helpdesk.handover {
        Some(HelpdeskHandoverConfig::Connector { connector, target }) => {
            let declared = ctx
                .company
                .connectors
                .iter()
                .find(|c| c.key == connector.as_str())
                .ok_or_else(|| {
                    format!(
                        "hand-over connector `{connector}` is not declared for company `{}`",
                        ctx.company.name
                    )
                })?;
            if !INTERNAL_HANDOVER_CONNECTOR_KINDS.contains(&declared.kind.as_str())
                || declared.admit == ConnectorAdmit::PublicVisitors
            {
                return Err(format!(
                    "connector `{connector}` (kind `{}`) is not permitted for owner hand-over notifications",
                    declared.kind
                ));
            }
            let client = ctx
                .connectors
                .open(ctx.admitted, &ctx.company.name, connector.as_str())
                .map_err(|e| e.to_string())?;
            let spec = TargetSpec::parse(target).map_err(|e| e.to_string())?;
            let resolved = client
                .resolve_target(&spec)
                .await
                .map_err(|e| e.to_string())?;
            match &resolved.kind {
                TargetKind::Direct { recipient } => client
                    .direct_message(recipient, summary, RequestContext::default())
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string()),
                TargetKind::Channel => {
                    let parts = split(summary, client.limits().message_chars);
                    for part in &parts {
                        client
                            .answer(
                                &resolved.conversation,
                                part,
                                None,
                                RequestContext::default(),
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    Ok(())
                }
            }
        }
        Some(HelpdeskHandoverConfig::Email(addr)) => {
            send_owner_email(ctx.company, addr, summary, ctx.deps).await
        }
        None => {
            // Fallback to transactional email when no internal messaging
            // hand-over connector is configured.
            let EmailAdmission::Admitted(email_cfg) = &ctx.company.email else {
                return Err("no owner hand-over route or transactional email configured".into());
            };
            let dest = email_cfg.reply_to.as_deref().unwrap_or(&email_cfg.from);
            send_owner_email(ctx.company, dest, summary, ctx.deps).await
        }
    }
}

async fn send_owner_email(
    company: &AdmittedCompany,
    to: &str,
    summary: &str,
    deps: &VisitorRuntimeDeps,
) -> Result<(), String> {
    let mut vars = BTreeMap::new();
    vars.insert(
        "company_name".into(),
        Value::String(company.name.to_string()),
    );
    vars.insert(
        "headline".into(),
        Value::String("Help-desk human hand-over requested".into()),
    );
    vars.insert("message".into(), Value::String(summary.to_owned()));
    let mut mail_ctx = MailContext::new(&deps.meter, "help_desk_flow");
    if let Some(ca) = deps.extra_smtp_root_ca_der.as_deref() {
        mail_ctx = mail_ctx.with_extra_root_ca_der(ca.as_slice());
    }
    crate::mail::send(
        company,
        &MailRequest {
            to: to.to_owned(),
            body: MailBody::Template {
                name: "notification".into(),
                variables: vars,
                subject_override: None,
            },
        },
        &mail_ctx,
    )
    .await
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Delivery transport used for an operator/administrator human reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HelpdeskReplyTransport {
    Channel,
    EmailFallback,
}

/// Receipt returned by [`send_helpdesk_reply`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpdeskReplyReceipt {
    pub company: ProjectSlug,
    pub channel_ref: String,
    pub connector: String,
    pub transport: HelpdeskReplyTransport,
    pub pieces: usize,
}

/// Input parameters for [`send_helpdesk_reply`].
pub struct HelpdeskReplyRequest<'a> {
    pub home: &'a Home,
    pub company: &'a ProjectSlug,
    pub channel_ref: &'a str,
    pub text: &'a str,
    pub builders: &'a [RegisteredKind],
    pub env_lookup: &'a dyn Fn(&str) -> Option<String>,
    pub meter: &'a CallMeter,
    pub now: Timestamp,
    pub extra_smtp_root_ca_der: Option<&'a [u8]>,
}

/// Sends a human operator/administrator reply back to a visitor conversation
/// (`instrukt helpdesk reply`, `UC-VA5`).
///
/// Late-reply email fallback invariant:
/// - Falls back to the visitor's verified email via `mail-delivery` ONLY when
///   zero pieces were delivered (`pieces_delivered == 0`), the connector
///   explicitly reported `ReplyWindowExpired` or `ChannelClosed`, AND the
///   channel holds an active unexpired `verified_email`.
/// - Partial deliveries (`pieces_delivered > 0`), transient/unknown errors
///   (`AnswerDisposition::Other`), and unverified/expired channels fail
///   explicitly without emailing.
pub fn send_helpdesk_reply(
    req: HelpdeskReplyRequest<'_>,
) -> Result<HelpdeskReplyReceipt, ConversationError> {
    if req.text.trim().is_empty() {
        return Err(ConversationError::Refused(
            "reply text must not be empty".into(),
        ));
    }
    let helpdesk_store = HelpdeskStore::new(req.home);
    let channel =
        load_channel_by_ref(&helpdesk_store, req.company, req.channel_ref)?.ok_or_else(|| {
            ConversationError::Refused(format!(
                "help-desk channel `{}` does not exist for company `{}`",
                req.channel_ref, req.company
            ))
        })?;

    let cfg = Configuration::load_company(req.home, req.company)?;
    let helpdesk_cfg = cfg.helpdesk()?;
    let now = req.now;
    let gate = instrukt_outside::Gate::new(
        Arc::new(move || now),
        Arc::new(std::time::Instant::now),
        instrukt_outside::Report::to(|_| {}),
    );
    let connector = open_company_connector(
        req.home,
        req.company,
        &channel.connector,
        ConnectorKinds {
            builders: req.builders,
            meter: req.meter,
        },
        req.env_lookup,
        "helpdesk.reply",
        gate,
    )?;

    let stored_ctx = channel
        .reply_context_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<StoredReplyContext>(raw).ok());
    let target_conv = stored_ctx
        .as_ref()
        .map(|s| s.provider_conversation.as_str())
        .unwrap_or_else(|| provider_conversation(&channel.conversation));
    let request_ctx = RequestContext::new(
        stored_ctx.as_ref().and_then(|s| s.registration.as_deref()),
        stored_ctx
            .as_ref()
            .and_then(|s| s.reply_reference.as_deref()),
    );

    let parts = split(req.text, connector.limits().message_chars);
    match post_direct_pieces_detailed(
        connector.as_ref(),
        target_conv,
        &parts,
        None,
        request_ctx,
        req.now,
    ) {
        Ok(receipts) => Ok(HelpdeskReplyReceipt {
            company: req.company.clone(),
            channel_ref: channel.channel_ref,
            connector: channel.connector,
            transport: HelpdeskReplyTransport::Channel,
            pieces: receipts.len(),
        }),
        Err(post_err) => {
            if post_err.pieces_delivered > 0 {
                return Err(ConversationError::Refused(format!(
                    "channel closed after delivering {} of {} piece(s): {} (not falling back to email to avoid duplicating partial delivery)",
                    post_err.pieces_delivered,
                    parts.len(),
                    post_err.cause
                )));
            }
            if !post_err.disposition.allows_email_fallback() {
                return Err(ConversationError::Refused(format!(
                    "channel delivery failed without window-closed/channel-closed disposition: {}",
                    post_err.cause
                )));
            }
            if !is_verified_link_active(&channel, helpdesk_cfg.retention, req.now) {
                return Err(ConversationError::Refused(format!(
                    "channel `{}` is closed or past its reply window ({}) and has no active verified email address; refusing to email an unverified address",
                    channel.channel_ref, post_err.cause
                )));
            }
            let verified_email = channel.verified_email.as_deref().ok_or_else(|| {
                ConversationError::Refused(
                    "channel has no verified email address for fallback".into(),
                )
            })?;

            let admitted =
                Admitted::load(req.home).map_err(|e| ConversationError::Refused(e.to_string()))?;
            let admitted_company = admitted.generation.company(req.company).ok_or_else(|| {
                ConversationError::Refused(format!(
                    "company `{}` could not be admitted for email fallback",
                    req.company
                ))
            })?;
            let mut vars = BTreeMap::new();
            vars.insert(
                "company_name".into(),
                Value::String(
                    helpdesk_cfg
                        .assistant_name
                        .clone()
                        .unwrap_or_else(|| req.company.to_string()),
                ),
            );
            vars.insert(
                "headline".into(),
                Value::String(format!(
                    "Reply from {}",
                    helpdesk_cfg
                        .owner_name
                        .as_deref()
                        .unwrap_or(req.company.as_str())
                )),
            );
            vars.insert("message".into(), Value::String(req.text.to_owned()));
            let mut mail_ctx = MailContext::new(req.meter, "helpdesk.reply.email_fallback");
            if let Some(ca) = req.extra_smtp_root_ca_der {
                mail_ctx = mail_ctx.with_extra_root_ca_der(ca);
            }
            instrukt_outside::runtime::block_on(crate::mail::send(
                admitted_company,
                &MailRequest {
                    to: verified_email.to_owned(),
                    body: MailBody::Template {
                        name: "notification".into(),
                        variables: vars,
                        subject_override: None,
                    },
                },
                &mail_ctx,
            ))
            .map_err(|e| ConversationError::Refused(format!("email fallback failed: {e}")))?
            .map_err(|e| ConversationError::Refused(format!("email fallback failed: {e}")))?;

            Ok(HelpdeskReplyReceipt {
                company: req.company.clone(),
                channel_ref: channel.channel_ref,
                connector: channel.connector,
                transport: HelpdeskReplyTransport::EmailFallback,
                pieces: 1,
            })
        }
    }
}

/// Real email-wall [`crate::website_chat::VisitorVerification`] adapter backed
/// by `state/helpdesk.db`, wired into the hosted website chat connector and
/// late-reply email delivery path (`SC-2`, `SC-6`, `UC-VA2`, `UC-VA5`,
/// `UC-EMC5`, `UC-EMC6`).
///
/// Strictly enforces company, connector, conversation, and sender
/// (`visitor:<conversation>`) isolation on both verification consumption and
/// verified-email lookup.
pub struct HelpdeskVisitorVerification {
    home: Home,
    clock: instrukt_connector::Clock,
}

impl HelpdeskVisitorVerification {
    pub fn new(home: Home, clock: instrukt_connector::Clock) -> Self {
        Self { home, clock }
    }
}

#[async_trait::async_trait]
impl crate::website_chat::VisitorVerification for HelpdeskVisitorVerification {
    async fn verify(
        &self,
        company: &str,
        connector: &str,
        link_token: &str,
    ) -> Result<crate::website_chat::VerifiedConversation, crate::website_chat::VerifyRefused> {
        let company_slug = ProjectSlug::parse(company)
            .map_err(|_| crate::website_chat::VerifyRefused::InvalidOrExpired)?;
        let home = self.home.clone();
        let connector_owned = connector.to_owned();
        let token_owned = link_token.to_owned();
        let now = (self.clock)();
        let outcome = tokio::task::spawn_blocking(move || {
            let sender_for_conv = |conv: &str| format!("visitor:{conv}");
            let res = instrukt_runner::jailed::consume_verification_token_for_connector(
                &home,
                &company_slug,
                &connector_owned,
                Some(&sender_for_conv),
                &token_owned,
                now,
            )?;
            if let instrukt_runner::jailed::VerificationOutcome::Verified(ref link) = res {
                instrukt_runner::webhooks::publish_verification_trigger_best_effort(
                    &home, link, now,
                );
            }
            Ok::<_, instrukt_runner::state::StateError>(res)
        })
        .await
        .map_err(|_| crate::website_chat::VerifyRefused::Unavailable)?
        .map_err(|_| crate::website_chat::VerifyRefused::Unavailable)?;

        match outcome {
            instrukt_runner::jailed::VerificationOutcome::Verified(link) => {
                Ok(crate::website_chat::VerifiedConversation {
                    conversation: link.conversation,
                })
            }
            instrukt_runner::jailed::VerificationOutcome::InvalidOrExpired
            | instrukt_runner::jailed::VerificationOutcome::AlreadyUsed => {
                Err(crate::website_chat::VerifyRefused::InvalidOrExpired)
            }
        }
    }

    async fn verified_email(
        &self,
        company: &str,
        connector: &str,
        conversation: &str,
    ) -> Result<Option<String>, crate::website_chat::VerificationLookupError> {
        let Ok(company_slug) = ProjectSlug::parse(company) else {
            return Ok(None);
        };
        let home = self.home.clone();
        let connector_owned = connector.to_owned();
        let conversation_owned = conversation.to_owned();
        let now = (self.clock)();
        tokio::task::spawn_blocking(move || {
            let Ok(cfg) = Configuration::load_company(&home, &company_slug) else {
                return Ok(None);
            };
            let Ok(helpdesk_cfg) = cfg.helpdesk() else {
                return Ok(None);
            };
            let expected_sender = format!("visitor:{conversation_owned}");
            let helpdesk_store = HelpdeskStore::new(&home);
            let channel = load_channel(
                &helpdesk_store,
                &company_slug,
                &connector_owned,
                &conversation_owned,
                &expected_sender,
            )
            .map_err(|err| crate::website_chat::VerificationLookupError(err.to_string()))?;
            let email = channel
                .filter(|ch| {
                    is_verified_link_active_for_sender(
                        ch,
                        &expected_sender,
                        helpdesk_cfg.retention,
                        now,
                    )
                })
                .and_then(|ch| ch.verified_email);
            Ok(email)
        })
        .await
        .map_err(|err| {
            crate::website_chat::VerificationLookupError(format!(
                "verified email lookup task failed: {err}"
            ))
        })?
    }
}
