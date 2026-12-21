//! Per-company inbound email responder configuration (`email_responders` in
//! `company.yaml`)
//! (`project/instrukt/spec/feature/company/inbound-mail-answering`,
//! `project/instrukt/spec/feature/configuration/company-homes`).

use std::collections::BTreeSet;

use serde_yaml_ng::Value;

use super::_connectors::ConnectorAdmit;
use super::_error::{ConfigError, Finding, FindingKind};
use super::_helpdesk::INTERNAL_HANDOVER_CONNECTOR_KINDS;
use super::_identity::company_key_from_repository;
use super::_interpolate::{join, key_text};
use super::_schema::{KeyFinding, NON_BLANK_PATTERN};
use crate::ids::{ProjectSlug, SnippetId};

/// Top-level `company.yaml` key for inbound email responders.
pub const EMAIL_RESPONDERS_KEY: &str = "email_responders";

/// Default shipped jailed inbound email answering procedure identifier.
pub const DEFAULT_EMAIL_ANSWERING_PROCEDURE: &str = "company/procedure/email-answering";

/// Default shipped jailed inbound email reviewing procedure identifier.
pub const DEFAULT_EMAIL_REVIEWING_PROCEDURE: &str = "company/procedure/email-reviewing";

/// Whether `key` belongs to the `email_responders` section.
pub(super) fn is_email_responders_key(key: &str) -> bool {
    key == EMAIL_RESPONDERS_KEY || key.starts_with("email_responders.")
}

/// Whether `finding` withholds inbound email responder admission without
/// breaking unrelated company capabilities.
pub fn withholds_email_responders(finding: &Finding) -> bool {
    is_email_responders_key(&finding.key)
}

/// Hard delivery switch for an inbound email responder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EmailResponderMode {
    /// Save replies strictly as drafts in the originating thread.
    #[default]
    Draft,
    /// Save the finalized draft and send it via a deterministic out-of-jail
    /// host MCP step independently of review outcome.
    Send,
}

impl EmailResponderMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "draft" => Some(Self::Draft),
            "send" => Some(Self::Send),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Send => "send",
        }
    }
}

/// Staff alert destination declared under `email_responders.<key>.alerts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmailResponderAlertConfig {
    /// Deliver to an internal company messaging connector (`slack` or `teams`).
    Connector {
        connector: ProjectSlug,
        target: String,
    },
    /// Deliver via the company's transactional SMTP path (`mail-delivery`).
    Email(String),
}

/// Bounded field mapping for the mailbox MCP server's message-listing tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailListToolConfig {
    pub name: String,
    pub mailbox_arg: String,
    pub cursor_arg: String,
    pub messages_field: String,
    pub cursor_field: String,
    pub id_field: String,
    pub thread_id_field: String,
    pub from_field: String,
    pub subject_field: String,
    pub text_field: String,
    pub html_field: String,
    pub received_at_field: String,
    pub attachments_field: String,
}

impl Default for EmailListToolConfig {
    fn default() -> Self {
        Self {
            name: "list_messages".into(),
            mailbox_arg: "mailbox".into(),
            cursor_arg: "cursor".into(),
            messages_field: "messages".into(),
            cursor_field: "cursor".into(),
            id_field: "id".into(),
            thread_id_field: "thread_id".into(),
            from_field: "from".into(),
            subject_field: "subject".into(),
            text_field: "text".into(),
            html_field: "html".into(),
            received_at_field: "received_at".into(),
            attachments_field: "attachments".into(),
        }
    }
}

/// Bounded field mapping for the mailbox MCP server's reply-draft tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailDraftToolConfig {
    pub name: String,
    pub mailbox_arg: String,
    pub thread_id_arg: String,
    pub in_reply_to_arg: String,
    pub to_arg: String,
    pub subject_arg: String,
    pub body_arg: String,
    pub idempotency_key_arg: Option<String>,
    pub draft_id_field: String,
}

impl Default for EmailDraftToolConfig {
    fn default() -> Self {
        Self {
            name: "create_reply_draft".into(),
            mailbox_arg: "mailbox".into(),
            thread_id_arg: "thread_id".into(),
            in_reply_to_arg: "in_reply_to".into(),
            to_arg: "to".into(),
            subject_arg: "subject".into(),
            body_arg: "body".into(),
            idempotency_key_arg: None,
            draft_id_field: "draft_id".into(),
        }
    }
}

/// Bounded field mapping for the mailbox MCP server's deterministic send tool
/// (invoked strictly outside the jail when `mode: send`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailSendToolConfig {
    pub name: String,
    pub mailbox_arg: String,
    pub draft_id_arg: String,
    pub thread_id_arg: Option<String>,
    pub idempotency_key_arg: Option<String>,
}

/// Provider-agnostic MCP tool mappings for one shared-mailbox responder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmailResponderToolsConfig {
    pub list: EmailListToolConfig,
    pub draft: EmailDraftToolConfig,
    pub send: Option<EmailSendToolConfig>,
}

/// One shared-mailbox inbound email responder configured in `company.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailResponderConfig {
    pub key: ProjectSlug,
    pub mailbox: String,
    pub server: ProjectSlug,
    pub mode: EmailResponderMode,
    pub review: bool,
    pub enabled: bool,
    pub procedure: Option<SnippetId>,
    pub reviewer_procedure: Option<SnippetId>,
    pub alerts: Option<EmailResponderAlertConfig>,
    pub tools: EmailResponderToolsConfig,
}

impl EmailResponderConfig {
    /// Effective authoring procedure snippet ID (`company/procedure/email-answering`
    /// unless overridden).
    pub fn effective_procedure(&self) -> Result<SnippetId, ConfigError> {
        match &self.procedure {
            Some(id) => Ok(id.clone()),
            None => SnippetId::parse(DEFAULT_EMAIL_ANSWERING_PROCEDURE).map_err(|e| {
                ConfigError::InvalidValue {
                    key: format!("email_responders.{}.procedure", self.key),
                    message: e.to_string(),
                }
            }),
        }
    }

    /// Effective reviewing procedure snippet ID (`company/procedure/email-reviewing`
    /// unless overridden).
    pub fn effective_reviewer_procedure(&self) -> Result<SnippetId, ConfigError> {
        match &self.reviewer_procedure {
            Some(id) => Ok(id.clone()),
            None => SnippetId::parse(DEFAULT_EMAIL_REVIEWING_PROCEDURE).map_err(|e| {
                ConfigError::InvalidValue {
                    key: format!("email_responders.{}.reviewer_procedure", self.key),
                    message: e.to_string(),
                }
            }),
        }
    }
}

fn finding(key: &str, kind: FindingKind, message: impl Into<String>) -> KeyFinding {
    KeyFinding::new(key, kind, message)
}

fn is_valid_single_line_text(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

fn is_valid_email_addr(raw: &str) -> bool {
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

fn check_non_blank_str(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    if !value.as_str().is_some_and(is_valid_single_line_text) {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a non-blank single-line string without control characters",
        ));
    }
}

fn check_procedure_id(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    match value.as_str().and_then(|s| SnippetId::parse(s).ok()) {
        Some(id) => {
            if id.taxonomy() != Some("procedure") {
                out.push(finding(
                    path,
                    FindingKind::InvalidValue,
                    format!("`{id}` is not a procedure snippet ID"),
                ));
            } else if id.domain().as_ref().map(|d| d.as_str()) == Some("system") {
                out.push(finding(
                    path,
                    FindingKind::InvalidValue,
                    "system procedures cannot be configured in email_responders",
                ));
            }
        }
        None => out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a valid procedure snippet ID (for example `company/procedure/email-answering` or `project/company-<name>/procedure/...`)",
        )),
    }
}

fn check_alerts(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping declaring either `connector` + `target` or `email`",
        ));
        return;
    };
    let has_connector = map.contains_key("connector");
    let has_target = map.contains_key("target");
    let has_email = map.contains_key("email");
    if has_email && (has_connector || has_target) {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "declare either `connector` + `target` or `email`, not both",
        ));
    } else if !has_email && !has_connector && !has_target {
        out.push(finding(
            path,
            FindingKind::Missing,
            "missing alert destination; declare `connector` + `target` or `email`",
        ));
    } else if has_connector != has_target {
        let missing = if has_connector { "target" } else { "connector" };
        out.push(finding(
            &join(path, missing),
            FindingKind::Missing,
            format!("missing; `{missing}` is required alongside connector alert routing"),
        ));
    }
    for (k, v) in map {
        let k_str = key_text(k);
        let at = join(path, &k_str);
        match k_str.as_str() {
            "connector" => {
                if !v.as_str().is_some_and(|s| ProjectSlug::parse(s).is_ok()) {
                    out.push(finding(
                        &at,
                        FindingKind::InvalidValue,
                        "expected a valid company connector slug",
                    ));
                }
            }
            "target" => check_non_blank_str(v, &at, out),
            "email" => {
                if !v.as_str().is_some_and(is_valid_email_addr) {
                    out.push(finding(
                        &at,
                        FindingKind::InvalidValue,
                        "expected a valid staff alert email address",
                    ));
                }
            }
            _ => out.push(finding(
                &at,
                FindingKind::UnknownKey,
                "unknown key in email_responders.<key>.alerts; expected `connector` + `target` or `email`",
            )),
        }
    }
}

fn check_list_tool(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    for (k, v) in map {
        let k_str = key_text(k);
        let at = join(path, &k_str);
        match k_str.as_str() {
            "name" | "mailbox_arg" | "cursor_arg" | "messages_field" | "cursor_field"
            | "id_field" | "thread_id_field" | "from_field" | "subject_field" | "text_field"
            | "html_field" | "received_at_field" | "attachments_field" => {
                check_non_blank_str(v, &at, out);
            }
            _ => out.push(finding(
                &at,
                FindingKind::UnknownKey,
                "unknown key in list tool mapping",
            )),
        }
    }
}

fn check_draft_tool(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    for (k, v) in map {
        let k_str = key_text(k);
        let at = join(path, &k_str);
        match k_str.as_str() {
            "name"
            | "mailbox_arg"
            | "thread_id_arg"
            | "in_reply_to_arg"
            | "to_arg"
            | "subject_arg"
            | "body_arg"
            | "idempotency_key_arg"
            | "draft_id_field" => {
                check_non_blank_str(v, &at, out);
            }
            _ => out.push(finding(
                &at,
                FindingKind::UnknownKey,
                "unknown key in draft tool mapping",
            )),
        }
    }
}

fn check_send_tool(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    if !map.contains_key("name") {
        out.push(finding(
            &join(path, "name"),
            FindingKind::Missing,
            "missing; MCP tool name for deterministic out-of-jail sending",
        ));
    }
    for (k, v) in map {
        let k_str = key_text(k);
        let at = join(path, &k_str);
        match k_str.as_str() {
            "name" | "mailbox_arg" | "draft_id_arg" | "thread_id_arg" | "idempotency_key_arg" => {
                check_non_blank_str(v, &at, out);
            }
            _ => out.push(finding(
                &at,
                FindingKind::UnknownKey,
                "unknown key in send tool mapping",
            )),
        }
    }
}

fn check_tools(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    for (k, v) in map {
        let k_str = key_text(k);
        let at = join(path, &k_str);
        match k_str.as_str() {
            "list" => check_list_tool(v, &at, out),
            "draft" => check_draft_tool(v, &at, out),
            "send" => check_send_tool(v, &at, out),
            _ => out.push(finding(
                &at,
                FindingKind::UnknownKey,
                "unknown key in email_responders.<key>.tools; expected `list`, `draft`, or `send`",
            )),
        }
    }
}

/// Structural validation of `company.yaml`'s optional `email_responders` map.
pub(super) fn check_email_responders(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(responders) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of responder slugs to shared-mailbox configurations",
        ));
        return;
    };
    let mut seen_mailboxes = BTreeSet::new();
    for (key, entry) in responders {
        let key_str = key_text(key);
        let at = join(path, &key_str);
        if ProjectSlug::parse(&key_str).is_err() {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                "an email responder key follows the grammar of a project slug",
            ));
        }
        let Some(fields) = entry.as_mapping() else {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                "expected a mapping",
            ));
            continue;
        };
        if !fields.contains_key("mailbox") {
            out.push(finding(
                &join(&at, "mailbox"),
                FindingKind::Missing,
                "missing; shared company mailbox email address",
            ));
        }
        if !fields.contains_key("server") {
            out.push(finding(
                &join(&at, "server"),
                FindingKind::Missing,
                "missing; declared company MCP server key under `mcp`",
            ));
        }
        let mode = match fields.get("mode").and_then(Value::as_str) {
            Some(raw) => EmailResponderMode::parse(raw).unwrap_or(EmailResponderMode::Draft),
            None => EmailResponderMode::Draft,
        };
        if mode == EmailResponderMode::Send {
            let has_send = fields
                .get("tools")
                .and_then(Value::as_mapping)
                .and_then(|t| t.get("send"))
                .is_some();
            if !has_send {
                out.push(finding(
                    &join(&at, "tools.send"),
                    FindingKind::Missing,
                    "`mode: send` requires `tools.send` declaring the host-invoked mailbox MCP send tool",
                ));
            }
        }
        for (field, field_val) in fields {
            let field_str = key_text(field);
            let field_at = join(&at, &field_str);
            match field_str.as_str() {
                "mailbox" => match field_val.as_str() {
                    Some(raw) if is_valid_email_addr(raw) => {
                        let normalized = raw.trim().to_lowercase();
                        if !seen_mailboxes.insert(normalized) {
                            out.push(finding(
                                &field_at,
                                FindingKind::InvalidValue,
                                "duplicate shared mailbox address across email_responders entries",
                            ));
                        }
                    }
                    _ => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        "expected a valid shared company mailbox email address",
                    )),
                },
                "server" => {
                    if !field_val
                        .as_str()
                        .is_some_and(|s| ProjectSlug::parse(s).is_ok())
                    {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected a valid company MCP server slug",
                        ));
                    }
                }
                "mode" => {
                    if !field_val
                        .as_str()
                        .is_some_and(|raw| EmailResponderMode::parse(raw).is_some())
                    {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected `draft` or `send`",
                        ));
                    }
                }
                "review" | "enabled" => {
                    if !field_val.is_bool() {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected true or false",
                        ));
                    }
                }
                "procedure" | "reviewer_procedure" => {
                    check_procedure_id(field_val, &field_at, out);
                }
                "alerts" => check_alerts(field_val, &field_at, out),
                "tools" => check_tools(field_val, &field_at, out),
                _ => out.push(finding(
                    &field_at,
                    FindingKind::UnknownKey,
                    "unknown key in email_responders entry; expected mailbox, server, mode, review, enabled, procedure, reviewer_procedure, alerts, or tools",
                )),
            }
        }
    }
}

/// Cross-field validation of `email_responders` references against the same
/// company document's `mcp`, `members`, `connectors`, `helpdesk`, and `email`
/// blocks, plus company-scoped reach for `project/<slug>/procedure/...`.
pub(super) fn check_email_responders_references(
    company: &ProjectSlug,
    value: &Value,
    out: &mut Vec<KeyFinding>,
) {
    let Some(responders) = value.get(EMAIL_RESPONDERS_KEY).and_then(Value::as_mapping) else {
        return;
    };
    let member_emails: BTreeSet<String> = value
        .get("members")
        .and_then(Value::as_mapping)
        .into_iter()
        .flatten()
        .filter_map(|(_, entry)| entry.get("email").and_then(Value::as_str))
        .map(|s| s.trim().to_lowercase())
        .collect();
    let mcp = value.get("mcp").and_then(Value::as_mapping);
    let connectors = value.get("connectors").and_then(Value::as_mapping);
    let has_helpdesk_handover = value
        .get("helpdesk")
        .and_then(Value::as_mapping)
        .and_then(|h| h.get("handover"))
        .is_some_and(|v| !v.is_null());
    let has_company_email = value
        .get(super::_email::EMAIL_KEY)
        .is_some_and(|v| !v.is_null());

    for (key, entry) in responders {
        let key_str = key_text(key);
        let at = join(EMAIL_RESPONDERS_KEY, &key_str);
        let Some(fields) = entry.as_mapping() else {
            continue;
        };

        // Shared mailboxes only: reject personal member email addresses.
        if let Some(mailbox) = fields.get("mailbox").and_then(Value::as_str)
            && member_emails.contains(&mailbox.trim().to_lowercase())
        {
            out.push(finding(
                &join(&at, "mailbox"),
                FindingKind::InvalidValue,
                format!(
                    "mailbox `{mailbox}` belongs to a company member; personal employee mailboxes are out of scope for `email_responders`"
                ),
            ));
        }

        // Declared MCP server with company service `login` (no interactive sign-in or member credentials).
        if let Some(server_key) = fields.get("server").and_then(Value::as_str) {
            match mcp.and_then(|m| m.get(server_key)).and_then(Value::as_mapping) {
                None => out.push(finding(
                    &join(&at, "server"),
                    FindingKind::UnresolvedReference,
                    format!(
                        "company `{company}` email_responders.{key_str}.server `{server_key}` is not declared under `mcp`"
                    ),
                )),
                Some(server_entry) => {
                    let has_login = server_entry.get("login").is_some_and(|v| !v.is_null());
                    let is_sign_in = server_entry
                        .get("speaker_login")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s == "sign_in")
                        || server_entry.get("sign_in").is_some_and(|v| !v.is_null());
                    let has_member_cred = server_entry
                        .get("credential")
                        .is_some_and(|v| !v.is_null());
                    if !has_login && (is_sign_in || has_member_cred) {
                        out.push(finding(
                            &join(&at, "server"),
                            FindingKind::InvalidValue,
                            format!(
                                "MCP server `{server_key}` uses interactive or member-scoped credentials without a company service `login` and cannot back unattended `email_responders`"
                            ),
                        ));
                    }
                }
            }
        }

        // Company-scoped procedure reach.
        for field in ["procedure", "reviewer_procedure"] {
            if let Some(raw_id) = fields.get(field).and_then(Value::as_str)
                && let Ok(id) = SnippetId::parse(raw_id)
                && let Some(slug) = id.project_slug()
                && company_key_from_repository(&slug).as_ref() != Some(company)
            {
                out.push(finding(
                    &join(&at, field),
                    FindingKind::InvalidValue,
                    format!(
                        "procedure `{id}` belongs to project `{slug}`, outside company `{company}`; reference a published domain procedure or `project/company-{company}/procedure/...`"
                    ),
                ));
            }
        }

        // Staff alert route: explicit alerts connector/email, or fallback to helpdesk.handover / company email.
        if let Some(alerts) = fields.get("alerts").and_then(Value::as_mapping) {
            if let Some(conn_key) = alerts.get("connector").and_then(Value::as_str) {
                match connectors
                    .and_then(|m| m.get(conn_key))
                    .and_then(Value::as_mapping)
                {
                    None => out.push(finding(
                        &join(&at, "alerts.connector"),
                        FindingKind::UnresolvedReference,
                        format!(
                            "company `{company}` email_responders.{key_str}.alerts.connector `{conn_key}` is not declared under `connectors`"
                        ),
                    )),
                    Some(conn_entry) => {
                        let resolved_kind = conn_entry
                            .get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or(conn_key);
                        if !INTERNAL_HANDOVER_CONNECTOR_KINDS.contains(&resolved_kind) {
                            out.push(finding(
                                &join(&at, "alerts.connector"),
                                FindingKind::InvalidValue,
                                format!(
                                    "connector `{conn_key}` has kind `{resolved_kind}`, which cannot receive internal staff alerts; use an internal messaging platform (`slack`, `teams`) or transactional email (`alerts.email`)"
                                ),
                            ));
                        }
                        let admit = conn_entry
                            .get("admit")
                            .and_then(Value::as_str)
                            .and_then(ConnectorAdmit::parse)
                            .unwrap_or_default();
                        if admit == ConnectorAdmit::PublicVisitors {
                            out.push(finding(
                                &join(&at, "alerts.connector"),
                                FindingKind::InvalidValue,
                                format!(
                                    "connector `{conn_key}` admits `public_visitors` and cannot receive internal staff alerts"
                                ),
                            ));
                        }
                    }
                }
            }
        } else if !has_helpdesk_handover && !has_company_email {
            out.push(finding(
                &join(&at, "alerts"),
                FindingKind::Missing,
                format!(
                    "company `{company}` email_responders.{key_str} has no staff alert route; configure `alerts` (internal connector or email), `helpdesk.handover`, or company `email` so unsafe/unscreenable mail can alert staff"
                ),
            ));
        }
    }
}

fn str_or(map: &serde_yaml_ng::Mapping, key: &str, default: &str) -> String {
    map.get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|| default.to_owned())
}

fn opt_str(map: &serde_yaml_ng::Mapping, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
}

/// Parses a validated `email_responders` map from `company.yaml`, sorted
/// deterministically by responder key.
pub(super) fn parse_email_responders(
    raw: Option<&Value>,
    company: Option<&ProjectSlug>,
) -> Result<Vec<EmailResponderConfig>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut findings = Vec::new();
    check_email_responders(raw, EMAIL_RESPONDERS_KEY, &mut findings);
    if let Some(company) = company {
        let mut wrapper = serde_yaml_ng::Mapping::new();
        wrapper.insert(Value::String(EMAIL_RESPONDERS_KEY.to_owned()), raw.clone());
        // Only check procedure reach here (cross-document checks run in validate/admit).
        if let Some(responders) = raw.as_mapping() {
            for (key, entry) in responders {
                let key_str = key_text(key);
                let at = join(EMAIL_RESPONDERS_KEY, &key_str);
                let Some(fields) = entry.as_mapping() else {
                    continue;
                };
                for field in ["procedure", "reviewer_procedure"] {
                    if let Some(raw_id) = fields.get(field).and_then(Value::as_str)
                        && let Ok(id) = SnippetId::parse(raw_id)
                        && let Some(slug) = id.project_slug()
                        && company_key_from_repository(&slug).as_ref() != Some(company)
                    {
                        findings.push(finding(
                            &join(&at, field),
                            FindingKind::InvalidValue,
                            format!(
                                "procedure `{id}` belongs to project `{slug}`, outside company `{company}`"
                            ),
                        ));
                    }
                }
            }
        }
    }
    if let Some(first) = findings.first() {
        return Err(ConfigError::InvalidValue {
            key: first.key.clone(),
            message: first.message.clone(),
        });
    }
    let Some(map) = raw.as_mapping() else {
        return Ok(Vec::new());
    };

    let mut out = Vec::new();
    for (key, entry) in map {
        let key_str = key_text(key);
        let slug = ProjectSlug::parse(&key_str).map_err(|e| ConfigError::InvalidValue {
            key: join(EMAIL_RESPONDERS_KEY, &key_str),
            message: e.to_string(),
        })?;
        let Some(fields) = entry.as_mapping() else {
            continue;
        };
        let mailbox = fields
            .get("mailbox")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_lowercase())
            .ok_or_else(|| ConfigError::InvalidValue {
                key: join(EMAIL_RESPONDERS_KEY, &join(&key_str, "mailbox")),
                message: "missing".into(),
            })?;
        let server_raw = fields
            .get("server")
            .and_then(Value::as_str)
            .ok_or_else(|| ConfigError::InvalidValue {
                key: join(EMAIL_RESPONDERS_KEY, &join(&key_str, "server")),
                message: "missing".into(),
            })?;
        let server = ProjectSlug::parse(server_raw).map_err(|e| ConfigError::InvalidValue {
            key: join(EMAIL_RESPONDERS_KEY, &join(&key_str, "server")),
            message: e.to_string(),
        })?;
        let mode = match fields.get("mode").and_then(Value::as_str) {
            Some(raw) => {
                EmailResponderMode::parse(raw).ok_or_else(|| ConfigError::InvalidValue {
                    key: join(EMAIL_RESPONDERS_KEY, &join(&key_str, "mode")),
                    message: "expected `draft` or `send`".into(),
                })?
            }
            None => EmailResponderMode::Draft,
        };
        let review = fields
            .get("review")
            .and_then(Value::as_bool)
            .unwrap_or(mode == EmailResponderMode::Send);
        let enabled = fields
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let procedure = fields
            .get("procedure")
            .and_then(Value::as_str)
            .map(|s| {
                SnippetId::parse(s).map_err(|e| ConfigError::InvalidValue {
                    key: join(EMAIL_RESPONDERS_KEY, &join(&key_str, "procedure")),
                    message: e.to_string(),
                })
            })
            .transpose()?;
        let reviewer_procedure = fields
            .get("reviewer_procedure")
            .and_then(Value::as_str)
            .map(|s| {
                SnippetId::parse(s).map_err(|e| ConfigError::InvalidValue {
                    key: join(EMAIL_RESPONDERS_KEY, &join(&key_str, "reviewer_procedure")),
                    message: e.to_string(),
                })
            })
            .transpose()?;
        let alerts = if let Some(a) = fields.get("alerts").and_then(Value::as_mapping) {
            if let Some(email) = a.get("email").and_then(Value::as_str) {
                Some(EmailResponderAlertConfig::Email(email.trim().to_owned()))
            } else if let (Some(conn), Some(target)) = (
                a.get("connector").and_then(Value::as_str),
                a.get("target").and_then(Value::as_str),
            ) {
                let connector =
                    ProjectSlug::parse(conn).map_err(|e| ConfigError::InvalidValue {
                        key: join(EMAIL_RESPONDERS_KEY, &join(&key_str, "alerts.connector")),
                        message: e.to_string(),
                    })?;
                Some(EmailResponderAlertConfig::Connector {
                    connector,
                    target: target.trim().to_owned(),
                })
            } else {
                None
            }
        } else {
            None
        };

        let tools_map = fields.get("tools").and_then(Value::as_mapping);
        let list = if let Some(lm) = tools_map
            .and_then(|t| t.get("list"))
            .and_then(Value::as_mapping)
        {
            let d = EmailListToolConfig::default();
            EmailListToolConfig {
                name: str_or(lm, "name", &d.name),
                mailbox_arg: str_or(lm, "mailbox_arg", &d.mailbox_arg),
                cursor_arg: str_or(lm, "cursor_arg", &d.cursor_arg),
                messages_field: str_or(lm, "messages_field", &d.messages_field),
                cursor_field: str_or(lm, "cursor_field", &d.cursor_field),
                id_field: str_or(lm, "id_field", &d.id_field),
                thread_id_field: str_or(lm, "thread_id_field", &d.thread_id_field),
                from_field: str_or(lm, "from_field", &d.from_field),
                subject_field: str_or(lm, "subject_field", &d.subject_field),
                text_field: str_or(lm, "text_field", &d.text_field),
                html_field: str_or(lm, "html_field", &d.html_field),
                received_at_field: str_or(lm, "received_at_field", &d.received_at_field),
                attachments_field: str_or(lm, "attachments_field", &d.attachments_field),
            }
        } else {
            EmailListToolConfig::default()
        };
        let draft = if let Some(dm) = tools_map
            .and_then(|t| t.get("draft"))
            .and_then(Value::as_mapping)
        {
            let d = EmailDraftToolConfig::default();
            EmailDraftToolConfig {
                name: str_or(dm, "name", &d.name),
                mailbox_arg: str_or(dm, "mailbox_arg", &d.mailbox_arg),
                thread_id_arg: str_or(dm, "thread_id_arg", &d.thread_id_arg),
                in_reply_to_arg: str_or(dm, "in_reply_to_arg", &d.in_reply_to_arg),
                to_arg: str_or(dm, "to_arg", &d.to_arg),
                subject_arg: str_or(dm, "subject_arg", &d.subject_arg),
                body_arg: str_or(dm, "body_arg", &d.body_arg),
                idempotency_key_arg: opt_str(dm, "idempotency_key_arg"),
                draft_id_field: str_or(dm, "draft_id_field", &d.draft_id_field),
            }
        } else {
            EmailDraftToolConfig::default()
        };
        let send = tools_map
            .and_then(|t| t.get("send"))
            .and_then(Value::as_mapping)
            .and_then(|sm| {
                let name = opt_str(sm, "name")?;
                Some(EmailSendToolConfig {
                    name,
                    mailbox_arg: str_or(sm, "mailbox_arg", "mailbox"),
                    draft_id_arg: str_or(sm, "draft_id_arg", "draft_id"),
                    thread_id_arg: opt_str(sm, "thread_id_arg"),
                    idempotency_key_arg: opt_str(sm, "idempotency_key_arg"),
                })
            });

        out.push(EmailResponderConfig {
            key: slug,
            mailbox,
            server,
            mode,
            review,
            enabled,
            procedure,
            reviewer_procedure,
            alerts,
            tools: EmailResponderToolsConfig { list, draft, send },
        });
    }
    out.sort_by(|a, b| a.key.as_str().cmp(b.key.as_str()));
    Ok(out)
}

/// JSON Schema for `company.yaml`'s `email_responders` map.
pub(super) fn email_responders_schema() -> serde_json::Value {
    let single_line = serde_json::json!({
        "type": "string",
        "pattern": NON_BLANK_PATTERN,
    });
    serde_json::json!({
        "type": "object",
        "description": "Shared company mailbox responders decoupled through declared company MCP servers (`instrukt mcp`).",
        "propertyNames": {
            "type": "string",
            "pattern": "^[a-z0-9][a-z0-9._-]*$"
        },
        "additionalProperties": {
            "type": "object",
            "additionalProperties": false,
            "required": ["mailbox", "server"],
            "properties": {
                "mailbox": {
                    "type": "string",
                    "pattern": "^[^\\s@]+@[^\\s@]+\\.[^\\s@]+$",
                    "description": "Shared company mailbox email address (for example `info@example.com`); personal employee member addresses are refused."
                },
                "server": {
                    "type": "string",
                    "pattern": "^[a-z0-9][a-z0-9._-]*$",
                    "description": "Declared company MCP server key under `mcp` with a company service `login`."
                },
                "mode": {
                    "type": "string",
                    "enum": ["draft", "send"],
                    "default": "draft",
                    "description": "Unconditional hard delivery switch: `draft` saves drafts only; `send` sends the finalized draft via a deterministic host step outside the jail independently of review."
                },
                "review": {
                    "type": "boolean",
                    "description": "Whether the bounded one-rewrite review loop runs (defaults to true in `send` mode and false in `draft` mode)."
                },
                "enabled": {
                    "type": "boolean",
                    "default": true,
                    "description": "Whether this responder entry is active."
                },
                "procedure": {
                    "type": "string",
                    "pattern": NON_BLANK_PATTERN,
                    "default": DEFAULT_EMAIL_ANSWERING_PROCEDURE,
                    "description": "Optional jailed authoring procedure snippet ID overriding `company/procedure/email-answering`."
                },
                "reviewer_procedure": {
                    "type": "string",
                    "pattern": NON_BLANK_PATTERN,
                    "default": DEFAULT_EMAIL_REVIEWING_PROCEDURE,
                    "description": "Optional jailed reviewing procedure snippet ID overriding `company/procedure/email-reviewing`."
                },
                "alerts": {
                    "type": "object",
                    "additionalProperties": false,
                    "description": "Staff alert route for unsafe/unscreenable mail and unresolved review findings (defaults to `helpdesk.handover` or company `email`).",
                    "properties": {
                        "connector": {
                            "type": "string",
                            "pattern": "^[a-z0-9][a-z0-9._-]*$",
                            "description": "Internal messaging connector key (`slack` or `teams`, never `public_visitors`)."
                        },
                        "target": single_line,
                        "email": {
                            "type": "string",
                            "pattern": "^[^\\s@]+@[^\\s@]+\\.[^\\s@]+$"
                        }
                    }
                },
                "tools": {
                    "type": "object",
                    "additionalProperties": false,
                    "description": "Provider-agnostic MCP tool and field mappings for list, draft, and optional host-side send operations.",
                    "properties": {
                        "list": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "name": single_line,
                                "mailbox_arg": single_line,
                                "cursor_arg": single_line,
                                "messages_field": single_line,
                                "cursor_field": single_line,
                                "id_field": single_line,
                                "thread_id_field": single_line,
                                "from_field": single_line,
                                "subject_field": single_line,
                                "text_field": single_line,
                                "html_field": single_line,
                                "received_at_field": single_line,
                                "attachments_field": single_line
                            }
                        },
                        "draft": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "name": single_line,
                                "mailbox_arg": single_line,
                                "thread_id_arg": single_line,
                                "in_reply_to_arg": single_line,
                                "to_arg": single_line,
                                "subject_arg": single_line,
                                "body_arg": single_line,
                                "idempotency_key_arg": single_line,
                                "draft_id_field": single_line
                            }
                        },
                        "send": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["name"],
                            "properties": {
                                "name": single_line,
                                "mailbox_arg": single_line,
                                "draft_id_arg": single_line,
                                "thread_id_arg": single_line,
                                "idempotency_key_arg": single_line
                            }
                        }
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
        match serde_yaml_ng::from_str(text) {
            Ok(v) => v,
            Err(e) => panic!("test yaml invalid: {e}"),
        }
    }

    #[test]
    fn mode_defaults_to_draft_and_review_defaults_to_mode_eq_send() {
        let parsed = parse_email_responders(
            Some(&yaml(
                "support:\n  mailbox: Support@Example.COM\n  server: mail-mcp\norders:\n  mailbox: orders@example.com\n  server: mail-mcp\n  mode: send\n  tools:\n    send:\n      name: send_draft\n",
            )),
            None,
        )
        .ok()
        .unwrap_or_default();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].key.as_str(), "orders");
        assert_eq!(parsed[0].mode, EmailResponderMode::Send);
        assert!(parsed[0].review);
        assert_eq!(parsed[1].key.as_str(), "support");
        assert_eq!(parsed[1].mailbox, "support@example.com");
        assert_eq!(parsed[1].mode, EmailResponderMode::Draft);
        assert!(!parsed[1].review);
    }

    #[test]
    fn rejects_personal_member_mailbox_missing_send_tool_and_missing_alert_route() {
        let doc = yaml(
            "members:\n  alice:\n    email: alice@example.com\nmcp:\n  mail:\n    url: https://mcp.example.com\n    login: '${MAIL_TOKEN}'\nemail_responders:\n  personal:\n    mailbox: alice@example.com\n    server: mail\n    mode: send\n",
        );
        let mut structural = Vec::new();
        if let Some(er) = doc.get(EMAIL_RESPONDERS_KEY) {
            check_email_responders(er, EMAIL_RESPONDERS_KEY, &mut structural);
        }
        assert!(
            structural
                .iter()
                .any(|f| f.key == "email_responders.personal.tools.send")
        );

        let company = ProjectSlug::parse("acme").ok();
        let mut refs = Vec::new();
        if let Some(c) = &company {
            check_email_responders_references(c, &doc, &mut refs);
        }
        assert!(
            refs.iter()
                .any(|f| f.key == "email_responders.personal.mailbox")
        );
        assert!(
            refs.iter()
                .any(|f| f.key == "email_responders.personal.alerts")
        );
    }
}
