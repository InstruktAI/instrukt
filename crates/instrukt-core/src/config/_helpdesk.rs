//! Per-company help-desk configuration (`helpdesk` in `company.yaml`)
//! (`project/instrukt/spec/feature/company/visitor-assistance`,
//! `project/instrukt/spec/feature/runner/procedure-isolation`,
//! `project/instrukt/spec/feature/configuration/layered-configuration`).

use jiff::SignedDuration;
use serde_yaml_ng::Value;

use super::_connectors::ConnectorAdmit;
use super::_error::{ConfigError, Finding, FindingKind};
use super::_interpolate::{join, key_text};
use super::_schema::{KeyFinding, NON_BLANK_PATTERN};
use super::_thread_retention::{
    SpanRefusal, UNREPRESENTABLE_SPAN_REASON, WHOLE_UNIT_SPAN_GRAMMAR, parse_whole_unit_span,
};
use crate::ids::{ProjectSlug, SnippetId};

/// Top-level `company.yaml` key for help-desk settings.
pub const HELPDESK_KEY: &str = "helpdesk";

/// Default shipped jailed public help-desk procedure identifier.
pub const DEFAULT_PUBLIC_HELPDESK_PROCEDURE: &str = "company/procedure/public-help-desk";

/// Default per-person UTC daily automated AI turn cap across all public channels of a company.
pub const DEFAULT_HELPDESK_DAILY_MESSAGE_CAP: u32 = 20;

/// Default quiet cooldown window suppressing duplicate owner alerts and visitor notices (30 minutes).
pub const DEFAULT_HELPDESK_QUIET_WINDOW_SECS: i64 = 30 * 60;

/// Default validity window for single-use email-verification links (30 minutes).
pub const DEFAULT_HELPDESK_VERIFICATION_TTL_SECS: i64 = 30 * 60;

/// Default inactivity retention for help-desk conversations and turns (90 days).
pub const DEFAULT_HELPDESK_CONVERSATIONS_RETENTION_SECS: i64 = 90 * 24 * 60 * 60;

/// Default retention for raw help-desk tool-call audit steps (30 days).
pub const DEFAULT_HELPDESK_TOOL_STEPS_RETENTION_SECS: i64 = 30 * 24 * 60 * 60;

/// Default independent retention for verified-channel links (180 days).
pub const DEFAULT_HELPDESK_VERIFIED_LINKS_RETENTION_SECS: i64 = 180 * 24 * 60 * 60;

/// Allowed internal messaging connector kinds for owner hand-over notifications.
/// Customer-facing channels such as WhatsApp and Telegram are never permitted.
pub const INTERNAL_HANDOVER_CONNECTOR_KINDS: [&str; 2] = ["slack", "teams"];

/// JSON Schema pattern for finite positive whole-unit duration spans.
const SPAN_PATTERN: &str = "^[1-9][0-9]*[smhdw]$";

/// Whether `key` belongs to the `helpdesk` section.
pub(super) fn is_helpdesk_key(key: &str) -> bool {
    key == HELPDESK_KEY || key.starts_with("helpdesk.")
}

/// Whether `finding` withholds help-desk/public-visitor admission without
/// breaking unrelated company capabilities.
pub fn withholds_helpdesk(finding: &Finding) -> bool {
    is_helpdesk_key(&finding.key)
}

/// Owner hand-over notification destination declared under `helpdesk.handover`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelpdeskHandoverConfig {
    /// Deliver to the company's own internal messaging platform (`slack` or `teams`).
    Connector {
        connector: ProjectSlug,
        target: String,
    },
    /// Deliver via the company's transactional SMTP path (`mail-delivery`).
    Email(String),
}

/// Optional company-configured customer lookup executed on a declared company
/// MCP server using its company service `login` (never interactive member sign-in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpdeskCustomerLookupConfig {
    pub server: ProjectSlug,
    pub tool: String,
    pub email_arg: String,
}

/// Per-company tiered retention windows for `state/helpdesk.db`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelpdeskRetentionConfig {
    /// Inactivity retention window for `helpdesk_conversations` and their turns.
    pub conversations: SignedDuration,
    /// Retention window for raw tool-call audit payloads (`helpdesk_steps`).
    /// Guaranteed `<= conversations`.
    pub tool_steps: SignedDuration,
    /// Independent retention window for verified-channel links.
    pub verified_links: SignedDuration,
}

impl Default for HelpdeskRetentionConfig {
    fn default() -> Self {
        Self {
            conversations: SignedDuration::from_secs(DEFAULT_HELPDESK_CONVERSATIONS_RETENTION_SECS),
            tool_steps: SignedDuration::from_secs(DEFAULT_HELPDESK_TOOL_STEPS_RETENTION_SECS),
            verified_links: SignedDuration::from_secs(
                DEFAULT_HELPDESK_VERIFIED_LINKS_RETENTION_SECS,
            ),
        }
    }
}

/// Company-level help-desk configuration parsed from `company.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpdeskConfig {
    pub assistant_name: Option<String>,
    pub owner_name: Option<String>,
    pub daily_message_cap: u32,
    pub quiet_window: SignedDuration,
    pub verification_ttl: SignedDuration,
    pub procedure: Option<SnippetId>,
    pub handover: Option<HelpdeskHandoverConfig>,
    pub customer_lookup: Option<HelpdeskCustomerLookupConfig>,
    pub retention: HelpdeskRetentionConfig,
}

impl Default for HelpdeskConfig {
    fn default() -> Self {
        Self {
            assistant_name: None,
            owner_name: None,
            daily_message_cap: DEFAULT_HELPDESK_DAILY_MESSAGE_CAP,
            quiet_window: SignedDuration::from_secs(DEFAULT_HELPDESK_QUIET_WINDOW_SECS),
            verification_ttl: SignedDuration::from_secs(DEFAULT_HELPDESK_VERIFICATION_TTL_SECS),
            procedure: None,
            handover: None,
            customer_lookup: None,
            retention: HelpdeskRetentionConfig::default(),
        }
    }
}

fn finding(key: &str, kind: FindingKind, message: impl Into<String>) -> KeyFinding {
    KeyFinding::new(key, kind, message)
}

fn is_valid_single_line_text(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

pub(super) fn is_valid_email_addr(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

fn parse_span_field(
    value: &Value,
    path: &str,
    out: &mut Vec<KeyFinding>,
) -> Option<SignedDuration> {
    let Some(text) = value.as_str() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            format!("expected {WHOLE_UNIT_SPAN_GRAMMAR}"),
        ));
        return None;
    };
    match parse_whole_unit_span(text) {
        Ok(span) => Some(span),
        Err(SpanRefusal::Grammar) => {
            out.push(finding(
                path,
                FindingKind::InvalidValue,
                format!("expected {WHOLE_UNIT_SPAN_GRAMMAR}"),
            ));
            None
        }
        Err(SpanRefusal::Unrepresentable) => {
            out.push(finding(
                path,
                FindingKind::InvalidValue,
                UNREPRESENTABLE_SPAN_REASON,
            ));
            None
        }
    }
}

/// Structural validation of `company.yaml`'s optional `helpdesk` block.
pub(super) fn check_helpdesk(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    for (key, field_val) in map {
        let key_str = key_text(key);
        let at = join(path, &key_str);
        match key_str.as_str() {
            "assistant_name" | "owner_name" => {
                if !field_val.as_str().is_some_and(is_valid_single_line_text) {
                    out.push(finding(
                        &at,
                        FindingKind::InvalidValue,
                        "expected a non-blank single-line display name without control characters",
                    ));
                }
            }
            "daily_message_cap" => {
                let valid = field_val
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .is_some_and(|n| n >= 1);
                if !valid {
                    out.push(finding(
                        &at,
                        FindingKind::InvalidValue,
                        "expected a positive integer (>= 1)",
                    ));
                }
            }
            "quiet_window" | "verification_ttl" => {
                let _ = parse_span_field(field_val, &at, out);
            }
            "procedure" => {
                if !field_val
                    .as_str()
                    .is_some_and(|s| SnippetId::parse(s).is_ok())
                {
                    out.push(finding(
                        &at,
                        FindingKind::InvalidValue,
                        "expected a valid procedure snippet id (for example `company/procedure/public-help-desk`)",
                    ));
                }
            }
            "handover" => check_handover(field_val, &at, out),
            "customer_lookup" => check_customer_lookup(field_val, &at, out),
            "retention" => check_retention(field_val, &at, out),
            _ => out.push(finding(
                &at,
                FindingKind::UnknownKey,
                "unknown key in helpdesk",
            )),
        }
    }
}

fn check_handover(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping with either `{connector, target}` or `{email}`",
        ));
        return;
    };
    for key in map.keys() {
        let key_str = key_text(key);
        if !matches!(key_str.as_str(), "connector" | "target" | "email") {
            out.push(finding(
                &join(path, &key_str),
                FindingKind::UnknownKey,
                "unknown key in helpdesk.handover; expected `connector`+`target` or `email`",
            ));
        }
    }
    let has_connector = map.get("connector").is_some_and(|v| !v.is_null());
    let has_target = map.get("target").is_some_and(|v| !v.is_null());
    let has_email = map.get("email").is_some_and(|v| !v.is_null());

    if has_email && (has_connector || has_target) {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "specify either `connector` + `target` or `email`, not both",
        ));
        return;
    }
    if !has_email && !has_connector && !has_target {
        out.push(finding(
            path,
            FindingKind::Missing,
            "expected either `connector` + `target` or `email`",
        ));
        return;
    }
    if has_email {
        if !map
            .get("email")
            .and_then(Value::as_str)
            .is_some_and(is_valid_email_addr)
        {
            out.push(finding(
                &join(path, "email"),
                FindingKind::InvalidValue,
                "expected a valid owner email address",
            ));
        }
        return;
    }
    match map.get("connector").and_then(Value::as_str) {
        Some(raw) if ProjectSlug::parse(raw).is_ok() => {}
        _ => out.push(finding(
            &join(path, "connector"),
            FindingKind::InvalidValue,
            "expected a declared internal connector slug (`slack` or `teams`)",
        )),
    }
    match map.get("target").and_then(Value::as_str) {
        Some(raw)
            if !raw.chars().any(char::is_control)
                && instrukt_connector::TargetSpec::parse(raw).is_ok() => {}
        _ => out.push(finding(
            &join(path, "target"),
            FindingKind::InvalidValue,
            "expected a non-empty target (`<email>`, `#<channel>`, or conversation id)",
        )),
    }
}

fn check_customer_lookup(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping with `server`, `tool`, and optional `email_arg`",
        ));
        return;
    };
    for key in map.keys() {
        let key_str = key_text(key);
        if !matches!(key_str.as_str(), "server" | "tool" | "email_arg") {
            out.push(finding(
                &join(path, &key_str),
                FindingKind::UnknownKey,
                "unknown key in helpdesk.customer_lookup",
            ));
        }
    }
    match map.get("server").and_then(Value::as_str) {
        Some(raw) if ProjectSlug::parse(raw).is_ok() => {}
        _ => out.push(finding(
            &join(path, "server"),
            FindingKind::InvalidValue,
            "expected a declared company MCP server slug",
        )),
    }
    match map.get("tool").and_then(Value::as_str) {
        Some(raw)
            if !raw.trim().is_empty()
                && !raw
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c == '*') => {}
        _ => out.push(finding(
            &join(path, "tool"),
            FindingKind::InvalidValue,
            "expected an exact MCP tool name without whitespace or wildcards",
        )),
    }
    if let Some(arg) = map.get("email_arg") {
        let valid = arg
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && !s.chars().any(char::is_control));
        if !valid {
            out.push(finding(
                &join(path, "email_arg"),
                FindingKind::InvalidValue,
                "expected a non-blank single-line JSON argument name",
            ));
        }
    }
}

fn check_retention(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping with optional `conversations`, `tool_steps`, and `verified_links` spans",
        ));
        return;
    };
    for key in map.keys() {
        let key_str = key_text(key);
        if !matches!(
            key_str.as_str(),
            "conversations" | "tool_steps" | "verified_links"
        ) {
            out.push(finding(
                &join(path, &key_str),
                FindingKind::UnknownKey,
                "unknown key in helpdesk.retention",
            ));
        }
    }
    let defaults = HelpdeskRetentionConfig::default();
    let conversations = map
        .get("conversations")
        .and_then(|v| parse_span_field(v, &join(path, "conversations"), out));
    let tool_steps = map
        .get("tool_steps")
        .and_then(|v| parse_span_field(v, &join(path, "tool_steps"), out));
    if let Some(v) = map.get("verified_links") {
        let _ = parse_span_field(v, &join(path, "verified_links"), out);
    }

    let effective_conversations = conversations.unwrap_or(defaults.conversations);
    if let Some(steps) = tool_steps
        && steps > effective_conversations
    {
        out.push(finding(
            &join(path, "tool_steps"),
            FindingKind::InvalidValue,
            "helpdesk.retention.tool_steps must not exceed helpdesk.retention.conversations",
        ));
    }
}

/// Cross-field validation of `helpdesk` references against the company's own
/// `connectors` and `mcp` declarations.
pub(super) fn check_helpdesk_references(
    company: &ProjectSlug,
    value: &Value,
    out: &mut Vec<KeyFinding>,
) {
    let Some(helpdesk) = value.get(HELPDESK_KEY).and_then(Value::as_mapping) else {
        return;
    };

    if let Some(handover) = helpdesk.get("handover").and_then(Value::as_mapping)
        && let Some(connector_key) = handover.get("connector").and_then(Value::as_str)
    {
        let connectors = value.get("connectors").and_then(Value::as_mapping);
        match connectors.and_then(|m| m.get(connector_key)).and_then(Value::as_mapping) {
            None => out.push(finding(
                "helpdesk.handover.connector",
                FindingKind::UnresolvedReference,
                format!(
                    "company `{company}` helpdesk.handover.connector `{connector_key}` is not declared under `connectors`"
                ),
            )),
            Some(entry) => {
                let resolved_kind = entry
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or(connector_key);
                if !INTERNAL_HANDOVER_CONNECTOR_KINDS.contains(&resolved_kind) {
                    out.push(finding(
                        "helpdesk.handover.connector",
                        FindingKind::InvalidValue,
                        format!(
                            "connector `{connector_key}` has kind `{resolved_kind}`, which cannot be used for owner hand-over notifications; only internal messaging platforms (`slack`, `teams`) or transactional email (`helpdesk.handover.email`) are permitted"
                        ),
                    ));
                }
                let admit = entry
                    .get("admit")
                    .and_then(Value::as_str)
                    .and_then(ConnectorAdmit::parse)
                    .unwrap_or_default();
                if admit == ConnectorAdmit::PublicVisitors {
                    out.push(finding(
                        "helpdesk.handover.connector",
                        FindingKind::InvalidValue,
                        format!(
                            "connector `{connector_key}` admits `public_visitors` and cannot receive internal owner hand-over notifications"
                        ),
                    ));
                }
            }
        }
    }

    if let Some(lookup) = helpdesk.get("customer_lookup").and_then(Value::as_mapping)
        && let Some(server_key) = lookup.get("server").and_then(Value::as_str)
    {
        let mcp = value.get("mcp").and_then(Value::as_mapping);
        match mcp.and_then(|m| m.get(server_key)).and_then(Value::as_mapping) {
            None => out.push(finding(
                "helpdesk.customer_lookup.server",
                FindingKind::UnresolvedReference,
                format!(
                    "company `{company}` helpdesk.customer_lookup.server `{server_key}` is not declared under `mcp`"
                ),
            )),
            Some(entry) => {
                let has_login = entry.get("login").is_some_and(|v| !v.is_null());
                let is_sign_in = entry
                    .get("speaker_login")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s == "sign_in")
                    || entry.get("sign_in").is_some_and(|v| !v.is_null());
                let has_member_cred = entry.get("credential").is_some_and(|v| !v.is_null());
                if !has_login && (is_sign_in || has_member_cred) {
                    out.push(finding(
                        "helpdesk.customer_lookup.server",
                        FindingKind::InvalidValue,
                        format!(
                            "MCP server `{server_key}` uses interactive or member-scoped credentials without a company service `login` and cannot be used for automated visitor customer lookup"
                        ),
                    ));
                }
            }
        }
    }
}

/// Parses a validated `helpdesk` block from `company.yaml`, returning defaults
/// when omitted.
pub(super) fn parse_helpdesk(raw: Option<&Value>) -> Result<HelpdeskConfig, ConfigError> {
    let Some(raw) = raw else {
        return Ok(HelpdeskConfig::default());
    };
    let mut findings = Vec::new();
    check_helpdesk(raw, HELPDESK_KEY, &mut findings);
    if let Some(first) = findings.first() {
        return Err(ConfigError::InvalidValue {
            key: first.key.clone(),
            message: first.message.clone(),
        });
    }
    let Some(map) = raw.as_mapping() else {
        return Ok(HelpdeskConfig::default());
    };
    let defaults = HelpdeskConfig::default();

    let assistant_name = map
        .get("assistant_name")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned());
    let owner_name = map
        .get("owner_name")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned());
    let daily_message_cap = map
        .get("daily_message_cap")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(defaults.daily_message_cap);
    let quiet_window = map
        .get("quiet_window")
        .and_then(Value::as_str)
        .and_then(|s| parse_whole_unit_span(s).ok())
        .unwrap_or(defaults.quiet_window);
    let verification_ttl = map
        .get("verification_ttl")
        .and_then(Value::as_str)
        .and_then(|s| parse_whole_unit_span(s).ok())
        .unwrap_or(defaults.verification_ttl);
    let procedure = map
        .get("procedure")
        .and_then(Value::as_str)
        .map(|s| {
            SnippetId::parse(s).map_err(|e| ConfigError::InvalidValue {
                key: "helpdesk.procedure".into(),
                message: e.to_string(),
            })
        })
        .transpose()?;

    let handover = if let Some(h) = map.get("handover").and_then(Value::as_mapping) {
        if let Some(email) = h.get("email").and_then(Value::as_str) {
            Some(HelpdeskHandoverConfig::Email(email.trim().to_owned()))
        } else if let (Some(conn), Some(target)) = (
            h.get("connector").and_then(Value::as_str),
            h.get("target").and_then(Value::as_str),
        ) {
            let connector = ProjectSlug::parse(conn).map_err(|e| ConfigError::InvalidValue {
                key: "helpdesk.handover.connector".into(),
                message: e.to_string(),
            })?;
            Some(HelpdeskHandoverConfig::Connector {
                connector,
                target: target.trim().to_owned(),
            })
        } else {
            None
        }
    } else {
        None
    };

    let customer_lookup = if let Some(l) = map.get("customer_lookup").and_then(Value::as_mapping) {
        let server_raw = l.get("server").and_then(Value::as_str).unwrap_or_default();
        let server = ProjectSlug::parse(server_raw).map_err(|e| ConfigError::InvalidValue {
            key: "helpdesk.customer_lookup.server".into(),
            message: e.to_string(),
        })?;
        let tool = l
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let email_arg = l
            .get("email_arg")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_owned())
            .unwrap_or_else(|| "email".to_owned());
        Some(HelpdeskCustomerLookupConfig {
            server,
            tool,
            email_arg,
        })
    } else {
        None
    };

    let retention = if let Some(retention_map) = map.get("retention").and_then(Value::as_mapping) {
        let r_defaults = HelpdeskRetentionConfig::default();
        let conversations = retention_map
            .get("conversations")
            .and_then(Value::as_str)
            .and_then(|s| parse_whole_unit_span(s).ok())
            .unwrap_or(r_defaults.conversations);
        let tool_steps = match retention_map
            .get("tool_steps")
            .and_then(Value::as_str)
            .and_then(|s| parse_whole_unit_span(s).ok())
        {
            Some(explicit) => explicit,
            None => r_defaults.tool_steps.min(conversations),
        };
        let verified_links = retention_map
            .get("verified_links")
            .and_then(Value::as_str)
            .and_then(|s| parse_whole_unit_span(s).ok())
            .unwrap_or(r_defaults.verified_links);
        HelpdeskRetentionConfig {
            conversations,
            tool_steps,
            verified_links,
        }
    } else {
        HelpdeskRetentionConfig::default()
    };

    Ok(HelpdeskConfig {
        assistant_name,
        owner_name,
        daily_message_cap,
        quiet_window,
        verification_ttl,
        procedure,
        handover,
        customer_lookup,
        retention,
    })
}

/// Editor JSON Schema for `company.yaml`'s optional `helpdesk` block.
pub(super) fn helpdesk_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "assistant_name": {
                "type": "string",
                "pattern": NON_BLANK_PATTERN,
                "description": "Display name introduced by the email-wall office assistant greeting."
            },
            "owner_name": {
                "type": "string",
                "pattern": NON_BLANK_PATTERN,
                "description": "Human owner or team name shown in hand-over notices."
            },
            "daily_message_cap": {
                "type": "integer",
                "minimum": 1,
                "default": DEFAULT_HELPDESK_DAILY_MESSAGE_CAP,
                "description": "Maximum automated jailed AI turns per canonical verified email address per UTC day across all public connectors of this company (default 20)."
            },
            "quiet_window": {
                "type": "string",
                "pattern": SPAN_PATTERN,
                "default": "30m",
                "description": "Quiet cooldown window suppressing duplicate owner alerts and waiting notices per conversation (default 30m)."
            },
            "verification_ttl": {
                "type": "string",
                "pattern": SPAN_PATTERN,
                "default": "30m",
                "description": "Validity window for single-use email-verification links (default 30m)."
            },
            "procedure": {
                "type": "string",
                "pattern": NON_BLANK_PATTERN,
                "default": DEFAULT_PUBLIC_HELPDESK_PROCEDURE,
                "description": "Default delivered jailed procedure executed for verified public visitors (defaults to `company/procedure/public-help-desk`)."
            },
            "handover": {
                "type": "object",
                "additionalProperties": false,
                "description": "Owner notification destination for human hand-over: either an internal `slack`/`teams` connector + target or a transactional email address.",
                "properties": {
                    "connector": {
                        "type": "string",
                        "pattern": "^[a-z0-9][a-z0-9._-]*$",
                        "description": "Declared internal messaging connector key (`slack` or `teams`; never WhatsApp, Telegram, or a public_visitors connector)."
                    },
                    "target": {
                        "type": "string",
                        "pattern": NON_BLANK_PATTERN,
                        "description": "Destination on the internal messaging connector (`<email>`, `#<channel>`, or conversation id)."
                    },
                    "email": {
                        "type": "string",
                        "pattern": "@",
                        "description": "Owner email address notified via transactional SMTP when no internal messaging platform is configured."
                    }
                }
            },
            "customer_lookup": {
                "type": "object",
                "additionalProperties": false,
                "required": ["server", "tool"],
                "description": "Optional customer lookup executed via a declared company MCP server using its company service `login` after email verification.",
                "properties": {
                    "server": {
                        "type": "string",
                        "pattern": "^[a-z0-9][a-z0-9._-]*$",
                        "description": "Declared company MCP server slug."
                    },
                    "tool": {
                        "type": "string",
                        "pattern": NON_BLANK_PATTERN,
                        "description": "Exact MCP tool name invoked with the verified email."
                    },
                    "email_arg": {
                        "type": "string",
                        "pattern": NON_BLANK_PATTERN,
                        "default": "email",
                        "description": "JSON argument name carrying the canonical verified email (default `email`)."
                    }
                }
            },
            "retention": {
                "type": "object",
                "additionalProperties": false,
                "description": "Tiered automatic retention windows for state/helpdesk.db.",
                "properties": {
                    "conversations": {
                        "type": "string",
                        "pattern": SPAN_PATTERN,
                        "default": "90d",
                        "description": "Inactivity window after last conversation activity before conversations and turns are pruned (whole-unit duration such as 90d)."
                    },
                    "tool_steps": {
                        "type": "string",
                        "pattern": SPAN_PATTERN,
                        "default": "30d",
                        "description": "Retention window for raw audited tool-call payloads in helpdesk_steps; must not exceed conversations (default 30d)."
                    },
                    "verified_links": {
                        "type": "string",
                        "pattern": SPAN_PATTERN,
                        "default": "180d",
                        "description": "Independent retention window for verified-channel links (default 180d)."
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn omitted_helpdesk_returns_shipped_defaults() {
        let cfg = parse_helpdesk(None).unwrap();
        assert_eq!(cfg.daily_message_cap, 20);
        assert_eq!(cfg.quiet_window, SignedDuration::from_mins(30));
        assert_eq!(cfg.verification_ttl, SignedDuration::from_mins(30));
        assert_eq!(cfg.procedure, None);
        assert_eq!(cfg.handover, None);
        assert_eq!(cfg.customer_lookup, None);
        assert_eq!(
            cfg.retention.conversations,
            SignedDuration::from_hours(90 * 24)
        );
        assert_eq!(
            cfg.retention.tool_steps,
            SignedDuration::from_hours(30 * 24)
        );
        assert_eq!(
            cfg.retention.verified_links,
            SignedDuration::from_hours(180 * 24)
        );
    }

    #[test]
    fn custom_retention_windows_parse_and_clamp_unset_tool_steps() {
        let cfg = parse_helpdesk(Some(&yaml(
            "retention:\n  conversations: 14d\n  verified_links: 365d\n",
        )))
        .unwrap();
        assert_eq!(
            cfg.retention.conversations,
            SignedDuration::from_hours(14 * 24)
        );
        assert_eq!(
            cfg.retention.tool_steps,
            SignedDuration::from_hours(14 * 24)
        );
        assert_eq!(
            cfg.retention.verified_links,
            SignedDuration::from_hours(365 * 24)
        );
    }

    #[test]
    fn parses_visitor_assistance_settings_handover_and_lookup() {
        let cfg = parse_helpdesk(Some(&yaml(
            r#"
assistant_name: Acme Office Assistant
owner_name: Alex
daily_message_cap: 15
quiet_window: 10m
verification_ttl: 45m
procedure: project/acme/procedure/custom-desk
handover:
  connector: slack
  target: alex@acme.test
customer_lookup:
  server: erpnext
  tool: find_customer
  email_arg: customer_email
"#,
        )))
        .unwrap();
        assert_eq!(cfg.assistant_name.as_deref(), Some("Acme Office Assistant"));
        assert_eq!(cfg.owner_name.as_deref(), Some("Alex"));
        assert_eq!(cfg.daily_message_cap, 15);
        assert_eq!(cfg.quiet_window, SignedDuration::from_mins(10));
        assert_eq!(cfg.verification_ttl, SignedDuration::from_mins(45));
        assert_eq!(
            cfg.procedure.as_ref().map(SnippetId::as_str),
            Some("project/acme/procedure/custom-desk")
        );
        assert_eq!(
            cfg.handover,
            Some(HelpdeskHandoverConfig::Connector {
                connector: ProjectSlug::parse("slack").unwrap(),
                target: "alex@acme.test".into(),
            })
        );
        assert_eq!(
            cfg.customer_lookup,
            Some(HelpdeskCustomerLookupConfig {
                server: ProjectSlug::parse("erpnext").unwrap(),
                tool: "find_customer".into(),
                email_arg: "customer_email".into(),
            })
        );
    }

    #[test]
    fn rejects_invalid_handover_combinations_and_non_internal_connectors() {
        let mut both = Vec::new();
        check_helpdesk(
            &yaml("handover:\n  connector: slack\n  target: '#ops'\n  email: a@acme.test\n"),
            HELPDESK_KEY,
            &mut both,
        );
        assert!(
            both.iter().any(|f| f.key == "helpdesk.handover"),
            "{both:?}"
        );

        let company = ProjectSlug::parse("acme").unwrap();
        let mut non_internal = Vec::new();
        check_helpdesk_references(
            &company,
            &yaml(
                r#"
connectors:
  whatsapp:
    handle: "@support"
    admit: public_visitors
helpdesk:
  handover:
    connector: whatsapp
    target: owner@acme.test
"#,
            ),
            &mut non_internal,
        );
        assert!(
            non_internal
                .iter()
                .any(|f| f.key == "helpdesk.handover.connector"),
            "{non_internal:?}"
        );
    }

    #[test]
    fn rejects_tool_steps_exceeding_conversations_and_invalid_spans() {
        let mut findings = Vec::new();
        check_helpdesk(
            &yaml("retention:\n  conversations: 14d\n  tool_steps: 30d\n"),
            HELPDESK_KEY,
            &mut findings,
        );
        assert!(
            findings
                .iter()
                .any(|f| f.key == "helpdesk.retention.tool_steps"),
            "{findings:?}"
        );

        let mut bad_span = Vec::new();
        check_helpdesk(
            &yaml("retention:\n  conversations: off\n"),
            HELPDESK_KEY,
            &mut bad_span,
        );
        assert!(
            bad_span
                .iter()
                .any(|f| f.key == "helpdesk.retention.conversations"),
            "{bad_span:?}"
        );
    }
}
