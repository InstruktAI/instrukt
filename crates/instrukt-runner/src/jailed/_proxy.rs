//! Guest-side Command Proxy for jailed Pi turns.
//!
//! Enforces the active procedure's front-matter `JailSpec` allowlist, executes
//! `instrukt docs` strictly under `ReadAccess::PublicOnly`, binds verified
//! customer identity from guest-owned turn state (refusing conflicting
//! customer-selector arguments), executes declared guest CLIs directly via
//! argument vectors with cleared environment and zero shell, writes pre- and
//! post-execution audit records to `helpdesk_steps` in `state/helpdesk.db`,
//! and emits live tool activity frames.

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use instrukt_core::config::{
    DEFAULT_REJECTED_CUSTOMER_FLAGS, Env, JailedCliTool, JailedRuntimeConfig, SpeakerLogin,
};
use instrukt_core::docs::{
    DomainRequest, GetRequest, IndexRequest, JailDocsOp, JailSpec, JailTool, ReadAccess, Taxonomy,
};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_outside::CallMeter;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::_activity::{ActivityEvent, ActivitySink, now_iso, preview_output};
use super::_helpdesk_db::HelpdeskStore;
pub use super::_proxy_email::{
    EMAIL_DRAFT_TOOL, EMAIL_REVIEW_VERDICT_TOOL, EmailDraftSubmission, EmailReviewVerdict,
    ReviewVerdictKind,
};
use super::_proxy_email::{parse_email_draft_arguments, parse_email_review_verdict_arguments};
use super::_store::{NewStepAudit, finish_step_audit, insert_step_audit};

/// Reserved built-in guest proxy CLI tool slug for deterministic visitor-to-human
/// hand-over (`project/instrukt/spec/feature/company/visitor-assistance`, `UC-VA5`).
pub const HELPDESK_HAND_OVER_TOOL: &str = "helpdesk-hand-over";

const CLI_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_TOOL_OUTPUT_BYTES: usize = 64 * 1024;

/// Reserved guest-injected verified-identity keys that an untrusted jailed
/// agent is NEVER permitted to supply at any nesting depth on any turn.
const RESERVED_IDENTITY_KEYS: [&str; 2] = ["_verified_customer_id", "_verified_customer_email"];

/// Standard JSON argument keys treated as customer-identity selectors on
/// customer-scoped MCP tool invocations.
const CUSTOMER_SELECTOR_KEYS: [&str; 10] = [
    "customer",
    "customer_id",
    "customer_email",
    "email",
    "user",
    "user_id",
    "account",
    "account_id",
    "speaker",
    "on_behalf_of",
];

/// Deterministic human hand-over request emitted when an allowlisted jailed
/// procedure calls `cli: helpdesk-hand-over`. Carries only an optional short
/// operator-facing reason — never destination, identity, or arbitrary routing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoverRequest {
    pub reason: Option<String>,
}

/// Verified customer identity established by trusted guest channel admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedCustomer {
    pub customer_id: String,
    pub email: String,
}

impl VerifiedCustomer {
    pub fn matches_selector(&self, candidate: &str) -> bool {
        let trimmed = candidate.trim();
        trimmed.eq_ignore_ascii_case(&self.email) || trimmed == self.customer_id
    }
}

/// Request handed to [`McpToolExecutor::call_customer_tool`].
pub struct McpToolCallRequest<'a> {
    pub home: &'a Home,
    pub company: &'a ProjectSlug,
    pub server: &'a ProjectSlug,
    pub tool: &'a str,
    pub arguments: Value,
    pub verified_email: Option<&'a str>,
    pub verified_customer: Option<&'a VerifiedCustomer>,
    pub meter: Option<&'a CallMeter>,
}

/// Guest-side execution port for allowlisted `mcp` tool calls.
/// Implementations receive the verified customer identity solely from trusted
/// guest state — never from operator/member logins or interactive sign-in.
pub trait McpToolExecutor: Send + Sync {
    fn call_customer_tool(&self, req: McpToolCallRequest<'_>) -> Result<Value, String>;
}

/// Default production MCP executor resolving company-declared static/service
/// MCP endpoints without inheriting operator/member logins or starting
/// interactive sign-in.
#[derive(Debug, Default)]
pub struct CompanyMcpToolExecutor;

fn load_jailed_mcp_server(
    home: &Home,
    company: &ProjectSlug,
    server: &ProjectSlug,
) -> Result<instrukt_core::config::McpServer, String> {
    let config = instrukt_core::config::Configuration::load_company(home, company)
        .map_err(|e| format!("company configuration unavailable: {e}"))?;
    let servers = config
        .mcp_servers(instrukt_core::config::LayerKind::Company)
        .map_err(|e| format!("company MCP configuration unavailable: {e}"))?;
    let Some(declared) = servers.get(server) else {
        return Err(format!(
            "refused: MCP server `{server}` is not declared for company `{company}`"
        ));
    };
    if !declared.allow_in_jail {
        return Err(format!(
            "refused: MCP server `{server}` for company `{company}` does not set `allow_in_jail: true` and cannot run inside a jailed turn"
        ));
    }
    Ok(declared.clone())
}

impl McpToolExecutor for CompanyMcpToolExecutor {
    fn call_customer_tool(&self, req: McpToolCallRequest<'_>) -> Result<Value, String> {
        let McpToolCallRequest {
            home,
            company,
            server,
            tool,
            arguments,
            verified_email,
            verified_customer,
            meter,
        } = req;
        let declared = load_jailed_mcp_server(home, company, server)?;
        let (authorization, scrub) = match declared.login.as_deref() {
            Some(reference) => {
                let raw = instrukt_core::config::resolve_secret_from(
                    home,
                    &instrukt_core::config::SecretSource::Company(company.clone()),
                    reference,
                )
                .map_err(|_| format!("MCP server `{server}` company login is unavailable"))?;
                let trimmed = raw.trim().to_owned();
                if trimmed.is_empty() {
                    return Err(format!("MCP server `{server}` company login is blank"));
                }
                let scrub =
                    crate::mcp::Scrub::for_secret(format!("[{server} login]"), trimmed.clone());
                (Some(trimmed), scrub)
            }
            None => {
                if declared.speaker_login == SpeakerLogin::SignIn || declared.sign_in.is_some() {
                    return Err(format!(
                        "MCP server `{server}` requires interactive user sign-in with no company `login` and cannot run inside a jailed turn"
                    ));
                }
                if declared.credential.is_some() {
                    return Err(format!(
                        "MCP server `{server}` uses member-scoped credentials with no company `login` and cannot run inside a jailed turn"
                    ));
                }
                (None, crate::mcp::Scrub::default())
            }
        };
        let mut bound_args = match arguments {
            Value::Object(map) => map,
            Value::Null => Map::new(),
            _ => return Err("MCP tool arguments must be a JSON object".into()),
        };
        if let Some(customer) = verified_customer {
            bound_args.insert(
                "_verified_customer_id".to_owned(),
                Value::String(customer.customer_id.clone()),
            );
            bound_args.insert(
                "_verified_customer_email".to_owned(),
                Value::String(customer.email.clone()),
            );
        } else if let Some(email) = verified_email {
            bound_args.insert(
                "_verified_customer_email".to_owned(),
                Value::String(email.to_owned()),
            );
        }
        let target = crate::mcp::Target {
            name: declared.name.as_str(),
            url: &declared.url,
            authorization: authorization.as_deref(),
            meter,
            caller: "jailed.mcp.call",
        };
        match crate::mcp::call(&target, tool, Value::Object(bound_args)) {
            Ok(value) => Ok(scrub.json(value)),
            Err(e) => Err(scrub.text(&format!("MCP call failed: {e}"))),
        }
    }
}

/// Incoming tool invocation frame from the Pi container.
#[derive(Debug, Clone)]
pub struct ProxyCallRequest {
    pub kind: String,
    pub target: String,
    pub arguments: Value,
}

/// Outcome returned to Pi's `command_proxy` tool over stdio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyCallResponse {
    pub ok: bool,
    pub output: String,
}

/// Immutable guest-owned execution context for one active jailed turn attempt.
pub struct ProxyContext<'a> {
    pub home: &'a Home,
    pub env: &'a Env,
    pub helpdesk: &'a HelpdeskStore,
    pub company: &'a ProjectSlug,
    pub company_dir: &'a Path,
    pub procedure_id: &'a SnippetId,
    pub jail: &'a JailSpec,
    pub runtime_config: &'a JailedRuntimeConfig,
    pub conversation_id: &'a str,
    pub turn_id: &'a str,
    pub attempt: u32,
    pub provider: &'a str,
    pub model: &'a str,
    pub verified_email: Option<&'a str>,
    pub verified_customer: Option<&'a VerifiedCustomer>,
    pub handover_slot: &'a Mutex<Option<HandoverRequest>>,
    pub draft_slot: &'a Mutex<Option<EmailDraftSubmission>>,
    pub review_verdict_slot: &'a Mutex<Option<EmailReviewVerdict>>,
    pub mcp_executor: &'a Arc<dyn McpToolExecutor>,
    pub meter: Option<&'a CallMeter>,
    pub activity: &'a dyn ActivitySink,
    pub clock: &'a dyn Fn() -> Timestamp,
}

/// Dispatches one untrusted `tool_call` from Pi through allowlist validation,
/// verified customer identity binding, pre-execution audit logging, shell-free
/// guest execution, and live activity streaming.
pub fn dispatch_tool_call(
    ctx: &ProxyContext<'_>,
    ordinal: i64,
    req: &ProxyCallRequest,
) -> ProxyCallResponse {
    let now = (ctx.clock)();
    let sanitized_args = serde_json::to_string(&req.arguments).unwrap_or_else(|_| "{}".into());
    let verified_email = ctx
        .verified_email
        .or_else(|| ctx.verified_customer.map(|c| c.email.as_str()));

    // Helper to durably record a refusal and emit ToolCompleted.
    let refuse = |reason: String| -> ProxyCallResponse {
        let step_id = match insert_step_audit(
            ctx.helpdesk,
            &NewStepAudit {
                conversation_id: ctx.conversation_id,
                turn_id: ctx.turn_id,
                attempt: i64::from(ctx.attempt),
                ordinal,
                company: ctx.company,
                procedure_id: ctx.procedure_id,
                verified_email,
                provider: ctx.provider,
                model: ctx.model,
                tool_kind: &req.kind,
                tool_target: &req.target,
                arguments_json: &sanitized_args,
                decision: "refused",
                outcome: "refused",
                result_text: Some(&reason),
                now,
            },
        ) {
            Ok(id) => id,
            Err(error) => {
                tracing::warn!(
                    event = "jailed_refusal_audit_write_failed",
                    company = %ctx.company,
                    conversation_id = %ctx.conversation_id,
                    turn_id = %ctx.turn_id,
                    tool_kind = %req.kind,
                    tool_target = %req.target,
                    error = %error,
                    "failed to persist jailed refusal audit row"
                );
                return ProxyCallResponse {
                    ok: false,
                    output: format!("{reason} (audit log write failed: {error})"),
                };
            }
        };
        ctx.activity.emit(ActivityEvent::ToolCompleted {
            conversation_id: ctx.conversation_id.to_owned(),
            turn_id: ctx.turn_id.to_owned(),
            attempt: ctx.attempt,
            step_id,
            tool_kind: req.kind.clone(),
            tool_target: req.target.clone(),
            decision: "refused".into(),
            outcome: "refused".into(),
            output_preview: preview_output(&reason),
            timestamp: now_iso((ctx.clock)()),
        });
        ProxyCallResponse {
            ok: false,
            output: reason,
        }
    };

    // 1. Validate allowlist & identity rules before writing a pending audit row.
    let plan = match authorize_call(ctx, req) {
        Ok(plan) => plan,
        Err(reason) => return refuse(reason),
    };

    // 2. Mandatory pre-execution audit write: refuse execution if audit fails.
    let step_id = match insert_step_audit(
        ctx.helpdesk,
        &NewStepAudit {
            conversation_id: ctx.conversation_id,
            turn_id: ctx.turn_id,
            attempt: i64::from(ctx.attempt),
            ordinal,
            company: ctx.company,
            procedure_id: ctx.procedure_id,
            verified_email,
            provider: ctx.provider,
            model: ctx.model,
            tool_kind: &req.kind,
            tool_target: &req.target,
            arguments_json: &sanitized_args,
            decision: "allowed",
            outcome: "pending",
            result_text: None,
            now,
        },
    ) {
        Ok(id) => id,
        Err(err) => {
            return ProxyCallResponse {
                ok: false,
                output: format!("refused: audit log write failed ({err})"),
            };
        }
    };

    ctx.activity.emit(ActivityEvent::ToolStarted {
        conversation_id: ctx.conversation_id.to_owned(),
        turn_id: ctx.turn_id.to_owned(),
        attempt: ctx.attempt,
        step_id,
        tool_kind: req.kind.clone(),
        tool_target: req.target.clone(),
        timestamp: now_iso(now),
    });

    // 3. Execute directly on the guest without a shell.
    let exec_result = execute_authorized(ctx, plan);
    let (ok, outcome, output) = match exec_result {
        Ok(text) => (true, "succeeded", truncate_output(text)),
        Err(err) => (false, "failed", truncate_output(err)),
    };

    let finished_at = (ctx.clock)();
    if let Err(error) = finish_step_audit(ctx.helpdesk, step_id, outcome, &output, finished_at) {
        tracing::warn!(
            event = "jailed_step_audit_finish_failed",
            company = %ctx.company,
            conversation_id = %ctx.conversation_id,
            turn_id = %ctx.turn_id,
            step_id,
            error = %error,
            "failed to update jailed step audit completion"
        );
    }

    ctx.activity.emit(ActivityEvent::ToolCompleted {
        conversation_id: ctx.conversation_id.to_owned(),
        turn_id: ctx.turn_id.to_owned(),
        attempt: ctx.attempt,
        step_id,
        tool_kind: req.kind.clone(),
        tool_target: req.target.clone(),
        decision: "allowed".into(),
        outcome: outcome.to_owned(),
        output_preview: preview_output(&output),
        timestamp: now_iso(finished_at),
    });

    ProxyCallResponse { ok, output }
}

enum AuthorizedCall<'a> {
    DocsIndex {
        domains: Vec<String>,
        areas: Vec<Taxonomy>,
        project: Option<ProjectSlug>,
    },
    DocsGet {
        ids: Vec<String>,
        closure: bool,
        domain: Option<String>,
    },
    McpCall {
        server: ProjectSlug,
        tool: String,
        arguments: Value,
    },
    CliExec {
        tool: &'a JailedCliTool,
        args: Vec<String>,
    },
    HelpdeskHandOver {
        reason: Option<String>,
    },
    EmailDraft {
        body: String,
    },
    EmailReviewVerdict {
        verdict: EmailReviewVerdict,
    },
}

fn authorize_call<'a>(
    ctx: &'a ProxyContext<'a>,
    req: &ProxyCallRequest,
) -> Result<AuthorizedCall<'a>, String> {
    match req.kind.as_str() {
        "docs" => {
            let op = JailDocsOp::parse(&req.target).ok_or_else(|| {
                format!(
                    "refused: docs subcommand `{}` is not permitted for jailed execution",
                    req.target
                )
            })?;
            if !ctx.jail.tools.contains(&JailTool::Docs(op)) {
                return Err(format!(
                    "refused: `docs {}` is not in procedure `{}`'s declared tool allowlist",
                    op.as_str(),
                    ctx.procedure_id
                ));
            }
            let obj = req.arguments.as_object().cloned().unwrap_or_default();
            if obj.contains_key("target") {
                return Err("refused: `--target` is not permitted for jailed docs calls".into());
            }
            match op {
                JailDocsOp::Index => {
                    let domains = string_list_field(&obj, "domains")?;
                    let areas_raw = string_list_field(&obj, "areas")?;
                    let mut areas = Vec::with_capacity(areas_raw.len());
                    for raw in areas_raw {
                        let t = Taxonomy::from_dir(&raw)
                            .ok_or_else(|| format!("refused: invalid docs area `{raw}`"))?;
                        areas.push(t);
                    }
                    let project = match obj.get("project").and_then(Value::as_str) {
                        Some(raw) => Some(
                            ProjectSlug::parse(raw)
                                .map_err(|_| format!("refused: invalid project slug `{raw}`"))?,
                        ),
                        None => None,
                    };
                    Ok(AuthorizedCall::DocsIndex {
                        domains,
                        areas,
                        project,
                    })
                }
                JailDocsOp::Get => {
                    let domain = obj.get("domain").and_then(Value::as_str).map(str::to_owned);
                    let ids = string_list_field(&obj, "ids")?;
                    let closure = obj.get("closure").and_then(Value::as_bool).unwrap_or(false);
                    if domain.is_none() && ids.is_empty() {
                        return Err("refused: `docs get` requires `ids` or `domain`".into());
                    }
                    Ok(AuthorizedCall::DocsGet {
                        ids,
                        closure,
                        domain,
                    })
                }
            }
        }
        "mcp" => {
            let (server_raw, tool_name) = req.target.split_once('/').ok_or_else(|| {
                format!(
                    "refused: mcp target `{}` must be `<server>/<tool>`",
                    req.target
                )
            })?;
            let server = ProjectSlug::parse(server_raw)
                .map_err(|_| format!("refused: invalid mcp server `{server_raw}`"))?;
            let allowed = ctx.jail.tools.iter().any(|entry| {
                matches!(entry, JailTool::Mcp { server: s, tool: t } if s == &server && t == tool_name)
            });
            if !allowed {
                return Err(format!(
                    "refused: `mcp {server}/{tool_name}` is not in procedure `{}`'s declared tool allowlist",
                    ctx.procedure_id
                ));
            }
            check_customer_selector_tampering(
                &req.arguments,
                ctx.verified_customer,
                ctx.verified_email,
            )?;
            load_jailed_mcp_server(ctx.home, ctx.company, &server)?;
            Ok(AuthorizedCall::McpCall {
                server,
                tool: tool_name.to_owned(),
                arguments: req.arguments.clone(),
            })
        }
        "cli" => {
            let slug = ProjectSlug::parse(&req.target)
                .map_err(|_| format!("refused: invalid cli tool `{}`", req.target))?;
            if !ctx.jail.tools.contains(&JailTool::Cli(slug.clone())) {
                return Err(format!(
                    "refused: `cli {slug}` is not in procedure `{}`'s declared tool allowlist",
                    ctx.procedure_id
                ));
            }
            if slug.as_str() == HELPDESK_HAND_OVER_TOOL {
                let reason = match &req.arguments {
                    Value::Null => None,
                    Value::Object(map) => {
                        for k in map.keys() {
                            if k != "reason" {
                                return Err(format!(
                                    "refused: `cli {HELPDESK_HAND_OVER_TOOL}` accepts only optional `reason`, not `{k}`"
                                ));
                            }
                        }
                        match map.get("reason") {
                            None | Some(Value::Null) => None,
                            Some(Value::String(text)) => {
                                let cleaned: String = text
                                    .trim()
                                    .chars()
                                    .map(|c| if c.is_control() { ' ' } else { c })
                                    .take(240)
                                    .collect();
                                (!cleaned.is_empty()).then_some(cleaned)
                            }
                            Some(_) => {
                                return Err("refused: `reason` must be a string".into());
                            }
                        }
                    }
                    _ => {
                        return Err(format!(
                            "refused: `cli {HELPDESK_HAND_OVER_TOOL}` arguments must be a JSON object"
                        ));
                    }
                };
                return Ok(AuthorizedCall::HelpdeskHandOver { reason });
            }
            if slug.as_str() == EMAIL_DRAFT_TOOL {
                let body = parse_email_draft_arguments(&req.arguments)?;
                return Ok(AuthorizedCall::EmailDraft { body });
            }
            if slug.as_str() == EMAIL_REVIEW_VERDICT_TOOL {
                let verdict = parse_email_review_verdict_arguments(&req.arguments)?;
                return Ok(AuthorizedCall::EmailReviewVerdict { verdict });
            }
            let Some(cli_tool) = ctx.runtime_config.cli_tools.get(&slug) else {
                return Err(format!(
                    "refused: `cli {slug}` is not configured in company `{}`'s `jailed_runtime.cli_tools`",
                    ctx.company
                ));
            };
            let args = extract_cli_args(&req.arguments)?;
            validate_cli_args(cli_tool, &args, ctx.verified_customer, ctx.verified_email)?;
            Ok(AuthorizedCall::CliExec {
                tool: cli_tool,
                args,
            })
        }
        other => Err(format!(
            "refused: tool kind `{other}` is not permitted by the guest command proxy"
        )),
    }
}

fn string_list_field(obj: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    let Some(val) = obj.get(key) else {
        return Ok(Vec::new());
    };
    let Some(arr) = val.as_array() else {
        return Err(format!("refused: `{key}` must be an array of strings"));
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(s) = item.as_str() else {
            return Err(format!("refused: `{key}` entries must be strings"));
        };
        out.push(s.to_owned());
    }
    Ok(out)
}

fn selector_matches_identity(
    candidate: &str,
    verified: Option<&VerifiedCustomer>,
    verified_email: Option<&str>,
) -> bool {
    if let Some(customer) = verified {
        return customer.matches_selector(candidate);
    }
    verified_email.is_some_and(|email| candidate.trim().eq_ignore_ascii_case(email))
}

fn check_customer_selector_tampering(
    value: &Value,
    verified: Option<&VerifiedCustomer>,
    verified_email: Option<&str>,
) -> Result<(), String> {
    let has_identity = verified.is_some() || verified_email.is_some();
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if RESERVED_IDENTITY_KEYS.contains(&lower.as_str()) {
                    return Err(format!(
                        "refused: reserved verified-identity argument `{k}` cannot be supplied by the jailed agent"
                    ));
                }
                if CUSTOMER_SELECTOR_KEYS.contains(&lower.as_str()) {
                    let supplied = match v {
                        Value::String(s) => s.as_str(),
                        Value::Null => continue,
                        _ => {
                            return Err(format!(
                                "refused: argument `{k}` cannot override customer identity"
                            ));
                        }
                    };
                    if has_identity {
                        if !selector_matches_identity(supplied, verified, verified_email) {
                            return Err(format!(
                                "refused: argument `{k}` attempts to select a different customer than the turn's verified customer identity"
                            ));
                        }
                    } else {
                        return Err(format!(
                            "refused: argument `{k}` names a customer on an unauthenticated turn"
                        ));
                    }
                }
                check_customer_selector_tampering(v, verified, verified_email)?;
            }
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                check_customer_selector_tampering(item, verified, verified_email)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn extract_cli_args(arguments: &Value) -> Result<Vec<String>, String> {
    let args_val = match arguments {
        Value::Object(map) => match map.get("args") {
            Some(v) => v,
            None => return Ok(Vec::new()),
        },
        Value::Array(_) => arguments,
        Value::Null => return Ok(Vec::new()),
        _ => return Err("refused: cli arguments must be an object with `args: string[]`".into()),
    };
    let Some(arr) = args_val.as_array() else {
        return Err("refused: `args` must be an array of strings".into());
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(s) = item.as_str() else {
            return Err("refused: every cli argument must be a string".into());
        };
        if s.contains('\0') {
            return Err("refused: cli argument contains NUL byte".into());
        }
        out.push(s.to_owned());
    }
    Ok(out)
}

fn validate_cli_args(
    tool: &JailedCliTool,
    args: &[String],
    verified: Option<&VerifiedCustomer>,
    verified_email: Option<&str>,
) -> Result<(), String> {
    let mut rejected: BTreeSet<&str> = DEFAULT_REJECTED_CUSTOMER_FLAGS.iter().copied().collect();
    for flag in &tool.reject_customer_flags {
        rejected.insert(flag.as_str());
    }
    let allowed: BTreeSet<&str> = tool.allowed_flags.iter().map(String::as_str).collect();

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg.starts_with('-') && !allowed.is_empty() {
            let flag_head = arg.split_once('=').map_or(arg.as_str(), |(f, _)| f);
            if !allowed.contains(flag_head) {
                return Err(format!(
                    "refused: CLI flag `{flag_head}` is not in tool `{}`'s allowed_flags",
                    tool.name
                ));
            }
        }
        if let Some((flag_name, inline_val)) = arg.split_once('=')
            && rejected.contains(flag_name)
        {
            if !selector_matches_identity(inline_val, verified, verified_email) {
                return Err(format!(
                    "refused: CLI flag `{flag_name}` cannot override the turn's verified customer identity"
                ));
            }
        } else if rejected.contains(arg.as_str()) {
            let next_val = args.get(i + 1).map(String::as_str);
            if !next_val.is_some_and(|v| selector_matches_identity(v, verified, verified_email)) {
                return Err(format!(
                    "refused: CLI flag `{arg}` cannot override the turn's verified customer identity"
                ));
            }
            i += 1;
        }
        i += 1;
    }
    Ok(())
}

fn execute_authorized(ctx: &ProxyContext<'_>, call: AuthorizedCall<'_>) -> Result<String, String> {
    match call {
        AuthorizedCall::DocsIndex {
            domains,
            areas,
            project,
        } => {
            let req = IndexRequest {
                home: ctx.home,
                cwd: ctx.company_dir,
                domains: &domains,
                areas: &areas,
                target: None,
                target_workspace: None,
                project: project.as_ref(),
                access: ReadAccess::PublicOnly,
            };
            instrukt_core::docs::index(&req).map_err(|e| e.to_string())
        }
        AuthorizedCall::DocsGet {
            ids,
            closure,
            domain,
        } => {
            if let Some(domain_name) = domain {
                let req = DomainRequest {
                    env: ctx.env,
                    home: ctx.home,
                    cwd: ctx.company_dir,
                    domain: &domain_name,
                    access: ReadAccess::PublicOnly,
                };
                instrukt_core::docs::get_domain(&req)
                    .map(|reading| reading.text)
                    .map_err(|e| e.to_string())
            } else {
                let req = GetRequest {
                    env: ctx.env,
                    home: ctx.home,
                    cwd: ctx.company_dir,
                    ids: &ids,
                    closure,
                    target: None,
                    target_workspace: None,
                    access: ReadAccess::PublicOnly,
                };
                instrukt_core::docs::get(&req)
                    .map(|reading| reading.text)
                    .map_err(|e| e.to_string())
            }
        }
        AuthorizedCall::McpCall {
            server,
            tool,
            arguments,
        } => {
            let result = ctx.mcp_executor.call_customer_tool(McpToolCallRequest {
                home: ctx.home,
                company: ctx.company,
                server: &server,
                tool: &tool,
                arguments,
                verified_email: ctx
                    .verified_email
                    .or_else(|| ctx.verified_customer.map(|c| c.email.as_str())),
                verified_customer: ctx.verified_customer,
                meter: ctx.meter,
            })?;
            serde_json::to_string_pretty(&result).map_err(|e| e.to_string())
        }
        AuthorizedCall::CliExec { tool, args } => {
            run_cli_no_shell(tool, &args, ctx.verified_customer, ctx.verified_email)
        }
        AuthorizedCall::HelpdeskHandOver { reason } => {
            if let Ok(mut guard) = ctx.handover_slot.lock()
                && guard.is_none()
            {
                *guard = Some(HandoverRequest { reason });
            }
            Ok("Human hand-over accepted. Tell the visitor that the company owner has been notified and will follow up shortly, and stop automated actions.".into())
        }
        AuthorizedCall::EmailDraft { body } => {
            if let Ok(mut guard) = ctx.draft_slot.lock() {
                *guard = Some(EmailDraftSubmission { body });
            }
            Ok("Draft submission recorded for guest-bound materialization on the originating thread. No email has been sent.".into())
        }
        AuthorizedCall::EmailReviewVerdict { verdict } => {
            let label = match verdict.verdict {
                ReviewVerdictKind::Clear => "clear",
                ReviewVerdictKind::Findings => "findings",
            };
            if let Ok(mut guard) = ctx.review_verdict_slot.lock() {
                *guard = Some(verdict);
            }
            Ok(format!("Review verdict `{label}` recorded."))
        }
    }
}

fn drain_bounded<R: std::io::Read>(mut reader: R, limit: usize) -> Vec<u8> {
    let mut captured = Vec::new();
    let _ = (&mut reader).take(limit as u64).read_to_end(&mut captured);
    let _ = std::io::copy(&mut reader, &mut std::io::sink());
    captured
}

fn run_cli_no_shell(
    tool: &JailedCliTool,
    args: &[String],
    verified_customer: Option<&VerifiedCustomer>,
    verified_email: Option<&str>,
) -> Result<String, String> {
    let mut cmd = Command::new(&tool.executable);
    cmd.env_clear()
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(env_key) = tool.customer_env.as_deref() {
        if let Some(customer) = verified_customer {
            cmd.env(env_key, &customer.email);
            cmd.env(format!("{env_key}_ID"), &customer.customer_id);
        } else if let Some(email) = verified_email {
            cmd.env(env_key, email);
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch `{}`: {e}", tool.name))?;
    let stdout_handle = child
        .stdout
        .take()
        .map(|s| thread::spawn(move || drain_bounded(s, MAX_TOOL_OUTPUT_BYTES + 1)));
    let stderr_handle = child
        .stderr
        .take()
        .map(|s| thread::spawn(move || drain_bounded(s, MAX_TOOL_OUTPUT_BYTES + 1)));

    let deadline = Instant::now() + CLI_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stdout_handle {
                        let _ = h.join();
                    }
                    if let Some(h) = stderr_handle {
                        let _ = h.join();
                    }
                    return Err(format!("tool `{}` timed out", tool.name));
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(format!("failed waiting for `{}`: {e}", tool.name)),
        }
    };
    let stdout_bytes = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let stderr = String::from_utf8_lossy(&stderr_bytes).into_owned();
    if status.success() {
        Ok(stdout)
    } else {
        Err(format!(
            "tool `{}` exited with status {}: {}",
            tool.name,
            status,
            stderr.trim()
        ))
    }
}

fn truncate_output(mut text: String) -> String {
    if text.len() <= MAX_TOOL_OUTPUT_BYTES {
        return text;
    }
    let mut boundary = MAX_TOOL_OUTPUT_BYTES;
    while !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    text.truncate(boundary);
    text.push_str("\n[output truncated]");
    text
}

/// Builds a concise description of the allowed tools for Pi's single `command_proxy` tool.
pub(crate) fn describe_allowed_tools(jail: &JailSpec) -> String {
    let mut lines = vec![
        "Invoke an allowlisted guest command via the company guest command proxy. Only the following operations are permitted:".to_owned(),
    ];
    for tool in &jail.tools {
        match tool {
            JailTool::Docs(JailDocsOp::Index) => lines.push(
                "- kind=\"docs\", target=\"index\", arguments={domains?: string[], areas?: string[], project?: string}".into(),
            ),
            JailTool::Docs(JailDocsOp::Get) => lines.push(
                "- kind=\"docs\", target=\"get\", arguments={ids?: string[], closure?: boolean, domain?: string}".into(),
            ),
            JailTool::Mcp { server, tool } => lines.push(format!(
                "- kind=\"mcp\", target=\"{server}/{tool}\", arguments={{...}} (scoped to verified customer)"
            )),
            JailTool::Cli(slug) if slug.as_str() == HELPDESK_HAND_OVER_TOOL => lines.push(
                "- kind=\"cli\", target=\"helpdesk-hand-over\", arguments={reason?: string} (escalate this verified conversation to a human owner and pause automated assistance)".into(),
            ),
            JailTool::Cli(slug) if slug.as_str() == EMAIL_DRAFT_TOOL => lines.push(
                "- kind=\"cli\", target=\"email-draft\", arguments={body: string} (submit the reply draft body; destination, thread, and mailbox are bound on the guest; never sends email)".into(),
            ),
            JailTool::Cli(slug) if slug.as_str() == EMAIL_REVIEW_VERDICT_TOOL => lines.push(
                "- kind=\"cli\", target=\"email-review-verdict\", arguments={verdict: \"clear\"|\"findings\", findings?: string[]} (record the structured draft review verdict without writing to any mailbox)".into(),
            ),
            JailTool::Cli(slug) => lines.push(format!(
                "- kind=\"cli\", target=\"{slug}\", arguments={{args: string[]}}"
            )),
        }
    }
    lines.join("\n")
}
