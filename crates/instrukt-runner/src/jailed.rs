//! Isolated procedure execution (`project/instrukt/spec/feature/runner/procedure-isolation`).
//!
//! Runs stranger-facing procedures in ephemeral per-turn networkless Docker
//! containers (`docker run --rm -i`, `--log-driver none`, `instrukt.jail=true`,
//! zero mounts) using Pi over an ordered per-company list of API-key providers,
//! with raw API keys kept strictly on the guest inside the Provider Gateway,
//! a single shell-free guest Command Proxy enforcing front-matter `jail.tools`,
//! `ReadAccess::PublicOnly` docs lookup, verified customer identity binding,
//! guest-owned durable history & call audit log in `state/helpdesk.db`
//! (ADR-0013) with bounded replay, tiered retention pruning, and GDPR
//! erase/export, local NATS live activity streaming, startup/periodic orphan
//! container reaping, and deduplicated `OperatorAttentionRequested` failure
//! episodes in `state/instrukt.db`.

mod _activity;
mod _container;
mod _email_responder_store;
mod _gateway;
mod _helpdesk_db;
mod _lifecycle;
mod _proxy;
mod _proxy_email;
mod _store;
mod _visitor;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use instrukt_core::config::{
    Configuration, Env, HelpdeskRetentionConfig, JailedRuntimeConfig, SecretSource, SecretValue,
    company_key_from_repository, resolve_secret_from,
};
use instrukt_core::docs::{GetRequest, JailSpec, ReadAccess};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_core::index::{GlobalIndex, IndexEntry, IndexScope};
use instrukt_outside::CallMeter;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use _activity::{
    ActivityEvent, ActivitySink, JAILED_ACTIVITY_STREAM, JAILED_ACTIVITY_SUBJECT_PATTERN,
    NatsActivitySink, NullActivitySink, RecordingActivitySink, activity_subject,
    connect_local_activity_sink, emit_verification_completed, prepare_activity_stream,
    purge_conversation_activity,
};
pub use _container::{
    AttemptCallbacks, AttemptFailure, AttemptResult, AttemptSpec, ContainerDriver,
    DEFAULT_ATTEMPT_TIMEOUT, DockerContainerDriver, EphemeralRunSpec, HistoryEntry,
    JAIL_CONTAINER_LABEL, JAIL_DEADLINE_LABEL_KEY, JAIL_HOME_LABEL_KEY, JAIL_TURN_LABEL_KEY,
    MAX_CONCURRENT_JAIL_CONTAINERS, ObservedJailContainer, ReapReport, build_jailed_image,
    docker_run_args, ephemeral_container_name, home_label_tag, reap_orphaned_containers,
    should_reap_container,
};
pub use _email_responder_store::{
    EmailMessageStatus, EmailResponderMessageRecord, RecordDraftedEmail, RecordUnsafeEmail,
    count_recent_email_sends_for_sender, load_email_responder_cursor, load_email_responder_message,
    record_email_drafted, record_email_screened_unsafe, record_email_sent,
    record_email_skipped_automated, save_email_responder_cursor,
};
pub use _gateway::{
    GatewayError, GatewayFailureKind, GatewayRequest, GatewayResponse, canonical_origin,
    classify_http_status, enforce_openrouter_no_training, forward_request, forward_request_metered,
    forward_request_streaming, resolve_upstream_url,
};
pub use _helpdesk_db::{HelpdeskStore, helpdesk_store};
pub(crate) use _helpdesk_db::{
    STATE_DB_HELPDESK_SPLIT_VERSION, copy_legacy_jailed_rows_from_state_db,
};
pub use _lifecycle::{
    HelpdeskEraseReport, HelpdeskExport, HelpdeskRetentionReport, WebsiteChatConversationExport,
    WebsiteChatMessageExport, build_bounded_history_entries, maintain_helpdesk, normalize_email,
    reap_on_startup,
};
pub use _proxy::{
    CompanyMcpToolExecutor, EMAIL_DRAFT_TOOL, EMAIL_REVIEW_VERDICT_TOOL, EmailDraftSubmission,
    EmailReviewVerdict, HandoverRequest, McpToolCallRequest, McpToolExecutor, ProxyCallRequest,
    ProxyCallResponse, ProxyContext, ReviewVerdictKind, VerifiedCustomer, dispatch_tool_call,
};
pub use _store::{
    FailureEpisode, FailureEpisodeKind, JailedConversationRecord, JailedStepRecord,
    JailedTurnRecord, PrincipalKind, open_failure_episodes,
};
pub use _visitor::{
    DailyCapDecision, DailyUsageRecord, HelpdeskChannelRecord, HumanWaitingOutcome,
    MAX_VERIFICATION_SENDS_PER_CONVERSATION, MAX_VERIFICATION_SENDS_PER_EMAIL,
    MIN_CONVERSATION_VERIFICATION_SPACING, MintVerificationOutcome, OpeningTurnStatus,
    VERIFICATION_THROTTLE_WINDOW, VerificationChallenge, VerificationOutcome, VerifiedChannelLink,
    VisitorChannelInput, VisitorChannelState, channel_ref_for, claim_processed_message,
    consume_verification_token, consume_verification_token_for_connector, extract_email_address,
    hash_verification_token, is_valid_verification_token_syntax, is_verified_link_active,
    is_verified_link_active_for_sender, link_jailed_conversation, list_channels,
    list_pending_opening_channels, load_channel, load_channel_by_ref, mark_handed_over,
    mark_opening_turn_completed, mint_verification_token, record_human_waiting,
    record_initial_greeting, release_daily_turn, resume_automated_handling,
    revoke_verification_challenge, save_customer_context, try_reserve_daily_turn,
    unclaim_processed_message, utc_day_string,
};

use crate::state::RunnerState;
use _activity::{FanoutActivitySink, now_iso};
use _lifecycle::{erase_for_channel, erase_for_email, export_for_email, prune_expired};
use _proxy::describe_allowed_tools;
use _store::{
    NewConversation, NewFailureEpisode, close_failure_episode, complete_turn, create_turn,
    fail_turn, find_turn_by_request, insert_conversation, load_audit_log, load_conversation,
    load_recent_completed_turns, load_steps_for_conversation, load_steps_for_turn, load_turns,
    open_failure_episode, reopen_failed_turn,
};

/// Hard safety cap on the number of recent completed `(user, assistant)` turns
/// replayed into a jailed turn (no LLM compaction).
pub const MAX_HISTORY_TURNS: usize = 50;

/// Hard safety cap on total UTF-8 bytes of replayed `(user, assistant)` history
/// text per jailed turn (32 KiB).
pub const MAX_HISTORY_BYTES: usize = 32 * 1024;

/// Opaque identifier of one jailed conversation stored in `state/helpdesk.db`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ConversationId(pub String);

impl ConversationId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Trusted guest-side admission context established by the calling channel
/// before invoking `jailed-runtime`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnAdmission {
    pub company: ProjectSlug,
    pub principal_kind: PrincipalKind,
    pub principal_id: String,
    pub verified_email: Option<String>,
    pub verified_customer: Option<VerifiedCustomer>,
    pub customer_summary: Option<String>,
}

impl TurnAdmission {
    pub fn visitor(company: ProjectSlug, visitor_id: impl Into<String>) -> Self {
        Self {
            company,
            principal_kind: PrincipalKind::Visitor,
            principal_id: visitor_id.into(),
            verified_email: None,
            verified_customer: None,
            customer_summary: None,
        }
    }

    /// Creates a verified visitor admission carrying canonical verified email
    /// even when no company customer record matched.
    pub fn verified_visitor(
        company: ProjectSlug,
        visitor_id: impl Into<String>,
        email: impl Into<String>,
    ) -> Self {
        Self {
            company,
            principal_kind: PrincipalKind::Visitor,
            principal_id: visitor_id.into(),
            verified_email: Some(email.into().trim().to_lowercase()),
            verified_customer: None,
            customer_summary: None,
        }
    }

    pub fn verified_customer(
        company: ProjectSlug,
        customer_id: impl Into<String>,
        email: impl Into<String>,
    ) -> Self {
        let cid = customer_id.into();
        let em = email.into().trim().to_lowercase();
        Self {
            company,
            principal_kind: PrincipalKind::Customer,
            principal_id: cid.clone(),
            verified_email: Some(em.clone()),
            verified_customer: Some(VerifiedCustomer {
                customer_id: cid,
                email: em,
            }),
            customer_summary: None,
        }
    }

    pub fn with_customer_summary(mut self, summary: Option<String>) -> Self {
        self.customer_summary = summary;
        self
    }

    /// Canonical verified email bound to this turn, whether or not a customer
    /// record matched.
    pub fn effective_verified_email(&self) -> Option<&str> {
        self.verified_email
            .as_deref()
            .or_else(|| self.verified_customer.as_ref().map(|c| c.email.as_str()))
    }
}

/// Complete durable conversation record returned for reloads and observers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationHistory {
    pub conversation: JailedConversationRecord,
    pub turns: Vec<JailedTurnRecord>,
    pub steps: Vec<JailedStepRecord>,
}

/// Outcome of one completed jailed turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnOutcome {
    pub conversation_id: String,
    pub turn_id: String,
    pub container_id: String,
    pub reply_text: String,
    pub provider: String,
    pub model: String,
    pub attempts: u32,
    pub steps: Vec<JailedStepRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handover: Option<HandoverRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted_draft: Option<EmailDraftSubmission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_verdict: Option<EmailReviewVerdict>,
}

/// Errors returned by `jailed-runtime` operations (never containing secrets).
#[derive(Debug, thiserror::Error)]
pub enum JailedError {
    #[error("procedure `{0}` is not a delivered published jailed procedure in company reach")]
    ProcedureNotJailed(SnippetId),
    #[error("company `{0}` does not configure `jailed_runtime` in company.yaml")]
    NotConfigured(ProjectSlug),
    #[error("jailed conversation `{0}` does not exist")]
    ConversationNotFound(String),
    #[error("caller is not authorized to access jailed conversation `{0}`")]
    UnauthorizedConversation(String),
    #[error("jailed turn request `{0}` is already running")]
    TurnInFlight(String),
    #[error("jailed container runtime unavailable: {0}")]
    ContainerRuntime(String),
    #[error("all configured jailed API-key candidates failed for company `{0}`")]
    AllCandidatesExhausted(ProjectSlug),
    #[error("invalid email address: {0}")]
    InvalidEmail(String),
    #[error("configuration error: {0}")]
    Config(#[from] instrukt_core::config::ConfigError),
    #[error("documentation error: {0}")]
    Docs(#[from] instrukt_core::docs::DocsError),
    #[error("index error: {0}")]
    Index(#[from] instrukt_core::index::IndexError),
    #[error("state error: {0}")]
    State(#[from] crate::state::StateError),
}

/// Coordinator executing jailed procedures against one `Home`.
pub struct JailedRuntime {
    home: Home,
    env: Env,
    driver: Arc<dyn ContainerDriver>,
    mcp_executor: Arc<dyn McpToolExecutor>,
    meter: Option<CallMeter>,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl JailedRuntime {
    pub fn new(home: Home, env: Env) -> Self {
        Self {
            home,
            env,
            driver: Arc::new(DockerContainerDriver::default()),
            mcp_executor: Arc::new(CompanyMcpToolExecutor),
            meter: None,
            clock: Arc::new(Timestamp::now),
        }
    }

    pub fn with_driver(mut self, driver: Arc<dyn ContainerDriver>) -> Self {
        self.driver = driver;
        self
    }

    pub fn with_mcp_executor(mut self, mcp_executor: Arc<dyn McpToolExecutor>) -> Self {
        self.mcp_executor = mcp_executor;
        self
    }

    pub fn with_meter(mut self, meter: CallMeter) -> Self {
        self.meter = Some(meter);
        self
    }

    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    /// Opens a new durable jailed conversation bound to `(company, procedure, principal)`.
    pub fn open_conversation(
        &self,
        admission: &TurnAdmission,
        procedure_id: &SnippetId,
    ) -> Result<ConversationId, JailedError> {
        let _ = resolve_jailed_procedure(&self.home, &admission.company, procedure_id)?;
        let _ = load_company_jailed_config(&self.home, &admission.company)?;
        let now = (self.clock)();
        let id = opaque_id(
            "jconv",
            &[
                admission.company.as_str(),
                procedure_id.as_str(),
                &admission.principal_id,
                &now.as_nanosecond().to_string(),
            ],
        );
        let helpdesk = HelpdeskStore::new(&self.home);
        insert_conversation(
            &helpdesk,
            &NewConversation {
                id: &id,
                company: &admission.company,
                procedure_id,
                principal_kind: admission.principal_kind,
                principal_id: &admission.principal_id,
                verified_email: admission.effective_verified_email(),
                now,
            },
        )?;
        Ok(ConversationId(id))
    }

    /// Executes one visitor or authenticated-customer turn inside an ephemeral
    /// jail container with ordered API-key provider failover.
    pub fn run_turn(
        &self,
        admission: &TurnAdmission,
        conversation_id: &ConversationId,
        request_id: &str,
        input_text: &str,
        activity: &dyn ActivitySink,
    ) -> Result<TurnOutcome, JailedError> {
        let state = RunnerState::new(&self.home);
        let helpdesk = HelpdeskStore::new(&self.home);
        let conv = load_conversation(&helpdesk, conversation_id.as_str())?
            .ok_or_else(|| JailedError::ConversationNotFound(conversation_id.0.clone()))?;
        let email_matches = match (
            conv.verified_email.as_deref(),
            admission.effective_verified_email(),
        ) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            (None, None) => true,
            _ => false,
        };
        if conv.company != admission.company
            || conv.principal_kind != admission.principal_kind
            || conv.principal_id != admission.principal_id
            || !email_matches
        {
            return Err(JailedError::UnauthorizedConversation(
                conversation_id.0.clone(),
            ));
        }

        // Idempotent replay when `request_id` already completed, safe retry if
        // a previous attempt for the same `request_id` failed, or refusal while
        // still in flight.
        let existing_turn = find_turn_by_request(&helpdesk, conversation_id.as_str(), request_id)?;
        if let Some(ref existing) = existing_turn {
            if existing.status == "completed" {
                let steps = load_steps_for_turn(&helpdesk, &existing.id)?;
                let handover = steps
                    .iter()
                    .find(|s| {
                        s.tool_kind == "cli"
                            && s.tool_target == _proxy::HELPDESK_HAND_OVER_TOOL
                            && s.decision == "allowed"
                            && s.outcome == "succeeded"
                    })
                    .map(|s| HandoverRequest {
                        reason: serde_json::from_str::<serde_json::Value>(&s.arguments_json)
                            .ok()
                            .and_then(|v| {
                                v.get("reason").and_then(|r| r.as_str()).map(str::to_owned)
                            }),
                    });
                let submitted_draft = steps
                    .iter()
                    .rev()
                    .find(|s| {
                        s.tool_kind == "cli"
                            && s.tool_target == _proxy::EMAIL_DRAFT_TOOL
                            && s.decision == "allowed"
                            && s.outcome == "succeeded"
                    })
                    .and_then(|s| serde_json::from_str::<serde_json::Value>(&s.arguments_json).ok())
                    .and_then(|v| {
                        v.get("body")
                            .and_then(|b| b.as_str())
                            .map(|b| EmailDraftSubmission {
                                body: b.trim().to_owned(),
                            })
                    });
                let review_verdict = steps
                    .iter()
                    .rev()
                    .find(|s| {
                        s.tool_kind == "cli"
                            && s.tool_target == _proxy::EMAIL_REVIEW_VERDICT_TOOL
                            && s.decision == "allowed"
                            && s.outcome == "succeeded"
                    })
                    .and_then(|s| {
                        serde_json::from_str::<EmailReviewVerdict>(&s.arguments_json).ok()
                    });
                return Ok(TurnOutcome {
                    conversation_id: conversation_id.0.clone(),
                    turn_id: existing.id.clone(),
                    container_id: String::new(),
                    reply_text: existing.reply_text.clone().unwrap_or_default(),
                    provider: existing.provider.clone().unwrap_or_default(),
                    model: existing.model.clone().unwrap_or_default(),
                    attempts: 0,
                    steps,
                    handover,
                    submitted_draft,
                    review_verdict,
                });
            }
            if existing.status == "running" {
                return Err(JailedError::TurnInFlight(request_id.to_owned()));
            }
        }

        let (proc_entry, jail) =
            resolve_jailed_procedure(&self.home, &admission.company, &conv.procedure_id)?;
        let runtime_config = load_company_jailed_config(&self.home, &admission.company)?;
        let base_prompt =
            load_procedure_prompt(&self.home, &self.env, &admission.company, &proc_entry)?;
        let system_prompt = append_guest_identity_context(&base_prompt, admission);
        let tool_description = describe_allowed_tools(&jail);
        let recent_turns_desc =
            load_recent_completed_turns(&helpdesk, conversation_id.as_str(), MAX_HISTORY_TURNS)?;
        let history =
            build_bounded_history_entries(&recent_turns_desc, MAX_HISTORY_TURNS, MAX_HISTORY_BYTES);

        let now = (self.clock)();
        let (turn_id, attempt_offset) = match existing_turn {
            Some(existing) => {
                let Some(offset) =
                    reopen_failed_turn(&helpdesk, &existing.id, conversation_id.as_str(), now)?
                else {
                    return Err(JailedError::TurnInFlight(request_id.to_owned()));
                };
                (existing.id, offset)
            }
            None => {
                let id = opaque_id(
                    "jturn",
                    &[
                        conversation_id.as_str(),
                        request_id,
                        &now.as_nanosecond().to_string(),
                    ],
                );
                let _ordinal = create_turn(
                    &helpdesk,
                    &id,
                    conversation_id.as_str(),
                    request_id,
                    admission.effective_verified_email(),
                    input_text,
                    now,
                )?;
                (id, 0)
            }
        };

        let company_dir = self.home.company_dir(&admission.company);
        let secret_source = SecretSource::Company(admission.company.clone());
        let mut last_failure_summary = String::from("all configured jailed candidates failed");
        let total_candidates = runtime_config.candidates.len();
        let fanout = FanoutActivitySink::new(activity, connect_local_activity_sink(&self.home));
        let activity: &dyn ActivitySink = &fanout;

        for (index, candidate) in runtime_config.candidates.iter().enumerate() {
            let attempt = attempt_offset + (index as u32) + 1;
            let slot_key = format!(
                "{}:{}",
                candidate.provider,
                sanitize_slot_key(&candidate.api_key)
            );
            let attempt_now = (self.clock)();
            activity.emit(ActivityEvent::Working {
                conversation_id: conversation_id.0.clone(),
                turn_id: turn_id.clone(),
                attempt,
                provider: candidate.provider.clone(),
                model: candidate.model.clone(),
                timestamp: now_iso(attempt_now),
            });

            // Resolve fresh company secret on every attempt so single-place key
            // rotation takes effect immediately without rebuilding containers.
            let api_key = match resolve_secret_from(&self.home, &secret_source, &candidate.api_key)
            {
                Ok(raw) => SecretValue::new(raw),
                Err(_) => {
                    let summary = format!(
                        "Jailed API key for company `{}` provider `{}` (`{}`) is missing or unreadable. Update it via `instrukt secrets set --company {}`.",
                        admission.company, candidate.provider, candidate.api_key, admission.company
                    );
                    if let Err(error) = open_failure_episode(
                        &self.home,
                        &state,
                        &NewFailureEpisode {
                            company: &admission.company,
                            slot_key: &slot_key,
                            kind: FailureEpisodeKind::AuthFailure,
                            provider: Some(&candidate.provider),
                            summary: &summary,
                            now: (self.clock)(),
                        },
                    ) {
                        tracing::warn!(
                            event = "jailed_failure_episode_open_failed",
                            company = %admission.company,
                            slot_key = %slot_key,
                            error = %error,
                            "failed to record jailed auth-failure episode"
                        );
                    }
                    last_failure_summary = summary;
                    continue;
                }
            };

            let handover_slot = Mutex::new(None);
            let draft_slot = Mutex::new(None);
            let review_verdict_slot = Mutex::new(None);
            let proxy_ctx = ProxyContext {
                home: &self.home,
                env: &self.env,
                helpdesk: &helpdesk,
                company: &admission.company,
                company_dir: &company_dir,
                procedure_id: &conv.procedure_id,
                jail: &jail,
                runtime_config: &runtime_config,
                conversation_id: conversation_id.as_str(),
                turn_id: &turn_id,
                attempt,
                provider: &candidate.provider,
                model: &candidate.model,
                verified_email: admission.effective_verified_email(),
                verified_customer: admission.verified_customer.as_ref(),
                handover_slot: &handover_slot,
                draft_slot: &draft_slot,
                review_verdict_slot: &review_verdict_slot,
                mcp_executor: &self.mcp_executor,
                meter: self.meter.as_ref(),
                activity,
                clock: self.clock.as_ref(),
            };

            let mut callbacks = CoordinatorCallbacks {
                proxy_ctx: &proxy_ctx,
                next_step_ordinal: 1,
                conversation_id: conversation_id.as_str(),
                turn_id: &turn_id,
                attempt,
                activity,
            };

            let spec = AttemptSpec {
                home: &self.home,
                company: &admission.company,
                procedure_id: &conv.procedure_id,
                turn_id: &turn_id,
                attempt,
                image: &runtime_config.image,
                candidate,
                api_key: &api_key,
                system_prompt: &system_prompt,
                tool_description: &tool_description,
                history: &history,
                input: input_text,
                now: attempt_now,
                meter: self.meter.as_ref(),
            };

            match self.driver.run_attempt(&spec, &mut callbacks) {
                Ok(result) => {
                    let done_at = (self.clock)();
                    if let Err(error) = close_failure_episode(
                        &state,
                        &admission.company,
                        &slot_key,
                        FailureEpisodeKind::AuthFailure,
                        done_at,
                    ) {
                        tracing::warn!(
                            event = "jailed_failure_episode_close_failed",
                            company = %admission.company,
                            slot_key = %slot_key,
                            error = %error,
                            "failed to close jailed auth-failure episode"
                        );
                    }
                    if let Err(error) = close_failure_episode(
                        &state,
                        &admission.company,
                        "all",
                        FailureEpisodeKind::CandidatesExhausted,
                        done_at,
                    ) {
                        tracing::warn!(
                            event = "jailed_failure_episode_close_failed",
                            company = %admission.company,
                            slot_key = "all",
                            error = %error,
                            "failed to close jailed candidates-exhausted episode"
                        );
                    }
                    complete_turn(
                        &helpdesk,
                        &turn_id,
                        conversation_id.as_str(),
                        &result.reply_text,
                        &candidate.provider,
                        &candidate.model,
                        done_at,
                    )?;
                    activity.emit(ActivityEvent::Completed {
                        conversation_id: conversation_id.0.clone(),
                        turn_id: turn_id.clone(),
                        attempt,
                        provider: candidate.provider.clone(),
                        model: candidate.model.clone(),
                        reply_text: result.reply_text.clone(),
                        timestamp: now_iso(done_at),
                    });
                    let handover = handover_slot.lock().ok().and_then(|mut g| g.take());
                    let submitted_draft = draft_slot.lock().ok().and_then(|mut g| g.take());
                    let review_verdict = review_verdict_slot.lock().ok().and_then(|mut g| g.take());
                    let steps = load_steps_for_turn(&helpdesk, &turn_id)?;
                    return Ok(TurnOutcome {
                        conversation_id: conversation_id.0.clone(),
                        turn_id,
                        container_id: result.container_id,
                        reply_text: result.reply_text,
                        provider: candidate.provider.clone(),
                        model: candidate.model.clone(),
                        attempts: attempt,
                        steps,
                        handover,
                        submitted_draft,
                        review_verdict,
                    });
                }
                Err(failure) => {
                    // If `cli: helpdesk-hand-over` already succeeded on this attempt,
                    // treat hand-over as terminal: do not fail over to a second
                    // provider or re-run tools.
                    if let Some(handover) = handover_slot.lock().ok().and_then(|mut g| g.take()) {
                        let done_at = (self.clock)();
                        let fallback_reply =
                            "A human team member has been notified and will follow up shortly.";
                        complete_turn(
                            &helpdesk,
                            &turn_id,
                            conversation_id.as_str(),
                            fallback_reply,
                            &candidate.provider,
                            &candidate.model,
                            done_at,
                        )?;
                        activity.emit(ActivityEvent::Completed {
                            conversation_id: conversation_id.0.clone(),
                            turn_id: turn_id.clone(),
                            attempt,
                            provider: candidate.provider.clone(),
                            model: candidate.model.clone(),
                            reply_text: fallback_reply.to_owned(),
                            timestamp: now_iso(done_at),
                        });
                        let steps = load_steps_for_turn(&helpdesk, &turn_id)?;
                        return Ok(TurnOutcome {
                            conversation_id: conversation_id.0.clone(),
                            turn_id,
                            container_id: String::new(),
                            reply_text: fallback_reply.to_owned(),
                            provider: candidate.provider.clone(),
                            model: candidate.model.clone(),
                            attempts: attempt,
                            steps,
                            handover: Some(handover),
                            submitted_draft: None,
                            review_verdict: None,
                        });
                    }
                    let fail_at = (self.clock)();
                    if failure.is_container_runtime {
                        fail_turn(
                            &helpdesk,
                            &turn_id,
                            conversation_id.as_str(),
                            &failure.summary,
                            fail_at,
                        )?;
                        activity.emit(ActivityEvent::Failed {
                            conversation_id: conversation_id.0.clone(),
                            turn_id: turn_id.clone(),
                            summary: failure.summary.clone(),
                            timestamp: now_iso(fail_at),
                        });
                        return Err(JailedError::ContainerRuntime(failure.summary));
                    }
                    if failure.kind == GatewayFailureKind::AuthFailure {
                        let summary = format!(
                            "Jailed API key authentication failed for company `{}` provider `{}` (`{}`). Replace the key via `instrukt secrets set --company {}`.",
                            admission.company,
                            candidate.provider,
                            candidate.api_key,
                            admission.company
                        );
                        if let Err(error) = open_failure_episode(
                            &self.home,
                            &state,
                            &NewFailureEpisode {
                                company: &admission.company,
                                slot_key: &slot_key,
                                kind: FailureEpisodeKind::AuthFailure,
                                provider: Some(&candidate.provider),
                                summary: &summary,
                                now: fail_at,
                            },
                        ) {
                            tracing::warn!(
                                event = "jailed_failure_episode_open_failed",
                                company = %admission.company,
                                slot_key = %slot_key,
                                error = %error,
                                "failed to record jailed auth-failure episode"
                            );
                        }
                    }
                    if failure.streamed_any_text && (index + 1) < total_candidates {
                        activity.emit(ActivityEvent::AttemptReset {
                            conversation_id: conversation_id.0.clone(),
                            turn_id: turn_id.clone(),
                            failed_attempt: attempt,
                            next_attempt: attempt + 1,
                            timestamp: now_iso(fail_at),
                        });
                    }
                    last_failure_summary = failure.summary;
                }
            }
        }

        let exhausted_at = (self.clock)();
        let exhausted_summary = format!(
            "All configured jailed API-key candidates ({total_candidates}) are unavailable for company `{}`. Inspect credentials with `instrukt config validate --company {}` and `instrukt events status`.",
            admission.company, admission.company
        );
        if let Err(error) = open_failure_episode(
            &self.home,
            &state,
            &NewFailureEpisode {
                company: &admission.company,
                slot_key: "all",
                kind: FailureEpisodeKind::CandidatesExhausted,
                provider: None,
                summary: &exhausted_summary,
                now: exhausted_at,
            },
        ) {
            tracing::warn!(
                event = "jailed_failure_episode_open_failed",
                company = %admission.company,
                slot_key = "all",
                error = %error,
                "failed to record jailed candidates-exhausted episode"
            );
        }
        fail_turn(
            &helpdesk,
            &turn_id,
            conversation_id.as_str(),
            &last_failure_summary,
            exhausted_at,
        )?;
        activity.emit(ActivityEvent::Failed {
            conversation_id: conversation_id.0.clone(),
            turn_id: turn_id.clone(),
            summary: exhausted_summary,
            timestamp: now_iso(exhausted_at),
        });
        Err(JailedError::AllCandidatesExhausted(
            admission.company.clone(),
        ))
    }

    /// Reads the complete guest-persisted history (turns + audited tool steps)
    /// of one jailed conversation from `state/helpdesk.db` for channel reloads
    /// and `lead-pickup`.
    pub fn history(
        &self,
        company: &ProjectSlug,
        conversation_id: &ConversationId,
    ) -> Result<ConversationHistory, JailedError> {
        let helpdesk = HelpdeskStore::new(&self.home);
        let conv = load_conversation(&helpdesk, conversation_id.as_str())?
            .ok_or_else(|| JailedError::ConversationNotFound(conversation_id.0.clone()))?;
        if &conv.company != company {
            return Err(JailedError::UnauthorizedConversation(
                conversation_id.0.clone(),
            ));
        }
        let turns = load_turns(&helpdesk, conversation_id.as_str())?;
        let steps = load_steps_for_conversation(&helpdesk, conversation_id.as_str())?;
        Ok(ConversationHistory {
            conversation: conv,
            turns,
            steps,
        })
    }

    /// Reads the durable call audit log for one company (optionally filtered to
    /// one procedure) from `state/helpdesk.db`.
    pub fn audit_log(
        &self,
        company: &ProjectSlug,
        procedure_id: Option<&SnippetId>,
    ) -> Result<Vec<JailedStepRecord>, JailedError> {
        let helpdesk = HelpdeskStore::new(&self.home);
        Ok(load_audit_log(&helpdesk, company, procedure_id)?)
    }

    /// GDPR right-of-access export: reads all conversations, turns, and audited
    /// tool steps matching `(company, email)` from one read-only snapshot of
    /// `state/helpdesk.db` without touching `state/instrukt.db`.
    pub fn export_by_email(
        &self,
        company: &ProjectSlug,
        email: &str,
    ) -> Result<HelpdeskExport, JailedError> {
        let normalized = normalize_email(email).map_err(JailedError::InvalidEmail)?;
        let helpdesk = HelpdeskStore::new(&self.home);
        Ok(export_for_email(&helpdesk, company, &normalized)?)
    }

    /// GDPR right-to-erasure deletion: atomically removes all conversations
    /// (cascading to turns and tool steps) and associated help-desk records for
    /// `(company, email)` from `state/helpdesk.db`, immediately runs `VACUUM` +
    /// `PRAGMA wal_checkpoint(TRUNCATE)`, and best-effort purges erased subjects
    /// from local `INSTRUKT_JAILED_ACTIVITY` without touching `state/instrukt.db`.
    pub fn erase_by_email(
        &self,
        company: &ProjectSlug,
        email: &str,
    ) -> Result<HelpdeskEraseReport, JailedError> {
        let normalized = normalize_email(email).map_err(JailedError::InvalidEmail)?;
        let helpdesk = HelpdeskStore::new(&self.home);
        let report = erase_for_email(&helpdesk, company, &normalized)?;
        if !report.erased_conversation_ids.is_empty() {
            purge_conversation_activity(&self.home, &report.erased_conversation_ids);
        }
        Ok(report)
    }

    /// Atomically erases one visitor channel record by opaque `channel_ref`
    /// (covering never-verified human-only contacts that have no email address),
    /// runs `VACUUM` + `PRAGMA wal_checkpoint(TRUNCATE)`, and purges local
    /// `INSTRUKT_JAILED_ACTIVITY` subjects.
    pub fn erase_by_channel(
        &self,
        company: &ProjectSlug,
        channel_ref: &str,
    ) -> Result<HelpdeskEraseReport, JailedError> {
        let helpdesk = HelpdeskStore::new(&self.home);
        let report = erase_for_channel(&helpdesk, company, channel_ref)?;
        if !report.erased_conversation_ids.is_empty() {
            purge_conversation_activity(&self.home, &report.erased_conversation_ids);
        }
        Ok(report)
    }

    /// Runs tiered automatic retention pruning and freelist reclamation over
    /// `state/helpdesk.db` using explicit per-company retention windows.
    pub fn prune_retention(
        &self,
        company_retentions: &BTreeMap<ProjectSlug, HelpdeskRetentionConfig>,
        now: Timestamp,
    ) -> Result<HelpdeskRetentionReport, JailedError> {
        let helpdesk = HelpdeskStore::new(&self.home);
        Ok(prune_expired(&helpdesk, company_retentions, now)?)
    }
}

struct CoordinatorCallbacks<'a> {
    proxy_ctx: &'a ProxyContext<'a>,
    next_step_ordinal: i64,
    conversation_id: &'a str,
    turn_id: &'a str,
    attempt: u32,
    activity: &'a dyn ActivitySink,
}

impl AttemptCallbacks for CoordinatorCallbacks<'_> {
    fn on_tool_call(&mut self, req: ProxyCallRequest) -> ProxyCallResponse {
        let ordinal = self.next_step_ordinal;
        self.next_step_ordinal += 1;
        dispatch_tool_call(self.proxy_ctx, ordinal, &req)
    }

    fn on_text_delta(&mut self, delta: &str) {
        self.activity.emit(ActivityEvent::TextDelta {
            conversation_id: self.conversation_id.to_owned(),
            turn_id: self.turn_id.to_owned(),
            attempt: self.attempt,
            delta: delta.to_owned(),
        });
    }
}

pub fn resolve_jailed_procedure(
    home: &Home,
    company: &ProjectSlug,
    procedure_id: &SnippetId,
) -> Result<(IndexEntry, JailSpec), JailedError> {
    let Some(index) = GlobalIndex::load_readable(home)? else {
        return Err(JailedError::ProcedureNotJailed(procedure_id.clone()));
    };
    let Some(entry) = index
        .snippets
        .into_iter()
        .find(|e| &e.id == procedure_id && e.taxonomy == "procedure" && e.delivered_by.is_empty())
    else {
        return Err(JailedError::ProcedureNotJailed(procedure_id.clone()));
    };
    let in_reach = match entry.scope {
        IndexScope::Global => entry.domain != "system",
        IndexScope::Local => {
            company_key_from_repository(&entry.source_project).as_ref() == Some(company)
        }
    };
    if !in_reach {
        return Err(JailedError::ProcedureNotJailed(procedure_id.clone()));
    }
    let Some(jail) = entry.jail.clone() else {
        return Err(JailedError::ProcedureNotJailed(procedure_id.clone()));
    };
    Ok((entry, jail))
}

fn load_company_jailed_config(
    home: &Home,
    company: &ProjectSlug,
) -> Result<JailedRuntimeConfig, JailedError> {
    let config = Configuration::load_company(home, company)?;
    config
        .jailed_runtime()?
        .ok_or_else(|| JailedError::NotConfigured(company.clone()))
}

fn load_procedure_prompt(
    home: &Home,
    env: &Env,
    company: &ProjectSlug,
    entry: &IndexEntry,
) -> Result<String, JailedError> {
    let company_dir = home.company_dir(company);
    let ids = vec![entry.id.as_str().to_owned()];
    // Read the jailed procedure body on the guest (using Company access so an
    // internal company-authored jailed procedure's own instructions can be
    // loaded), then strip all `docs::get` wrapper headers (`# WARNING:`,
    // `# Required reads (not loaded):`, YAML metadata containing `source:`)
    // and any `## Required reads` section so zero guest checkout paths,
    // non-public snippet IDs, or host diagnostics enter Docker's system prompt.
    let reading = instrukt_core::docs::get(&GetRequest {
        env,
        home,
        cwd: &company_dir,
        ids: &ids,
        closure: false,
        target: None,
        target_workspace: None,
        access: ReadAccess::Company(company.clone()),
    })?;
    Ok(sanitize_procedure_prompt(&reading.text))
}

fn sanitize_procedure_prompt(rendered: &str) -> String {
    let mut lines = rendered.lines();
    let mut saw_open_delim = false;
    for line in lines.by_ref() {
        if line.trim() == "---" {
            if saw_open_delim {
                break;
            }
            saw_open_delim = true;
        }
    }
    let body: Vec<&str> = if saw_open_delim {
        lines.collect()
    } else {
        rendered
            .lines()
            .filter(|l| {
                !l.starts_with("# WARNING:")
                    && !l.starts_with("# instrukt docs get:")
                    && !l.starts_with("source:")
            })
            .collect()
    };

    // Strip any `## Required reads` / `# Required reads` section and any host
    // warning lines so non-public prerequisite IDs and guest metadata never
    // leak into the untrusted container prompt.
    let mut out = Vec::with_capacity(body.len());
    let mut skipping_required_reads = false;
    for line in body {
        let trimmed = line.trim();
        if trimmed.starts_with("# WARNING:") || trimmed.starts_with("source:") {
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("# ") {
            if heading
                .trim()
                .to_ascii_lowercase()
                .starts_with("required reads")
            {
                skipping_required_reads = true;
                continue;
            }
            skipping_required_reads = false;
        } else if let Some(heading) = trimmed.strip_prefix("## ") {
            if heading.trim().eq_ignore_ascii_case("Required reads") {
                skipping_required_reads = true;
                continue;
            }
            skipping_required_reads = false;
        }
        if !skipping_required_reads {
            out.push(line);
        }
    }
    out.join("\n").trim().to_owned()
}

fn append_guest_identity_context(base_prompt: &str, admission: &TurnAdmission) -> String {
    let Some(email) = admission.effective_verified_email() else {
        return base_prompt.to_owned();
    };
    let mut section = String::from("\n\n## Verified Visitor Context (Guest-Verified)\n\n");
    section.push_str(&format!("- Verified email: `{email}`\n"));
    if let Some(customer) = &admission.verified_customer {
        section.push_str(&format!(
            "- Matched customer ID: `{}`\n",
            customer.customer_id
        ));
    }
    if let Some(summary) = &admission.customer_summary
        && !summary.trim().is_empty()
    {
        section.push_str(&format!("- Customer summary: {}\n", summary.trim()));
    }
    format!("{base_prompt}{section}")
}

fn sanitize_slot_key(secret_ref: &str) -> String {
    secret_ref
        .trim_start_matches("${")
        .trim_end_matches('}')
        .to_ascii_lowercase()
}

fn opaque_id(prefix: &str, parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    let digest = hex::encode(hasher.finalize());
    format!("{prefix}_{}", &digest[..20])
}

/// Read-only status projection surfaced inside `instrukt events status --json`.
pub fn events_status_json(home: &Home) -> serde_json::Value {
    let state = RunnerState::new(home);
    match open_failure_episodes(&state) {
        Ok(episodes) => serde_json::json!({
            "open_failure_episodes": episodes,
        }),
        Err(error) => serde_json::json!({
            "open_failure_episodes": [],
            "error": error.to_string(),
        }),
    }
}
