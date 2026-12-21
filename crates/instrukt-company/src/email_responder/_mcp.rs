//! Out-of-jail deterministic company mailbox MCP adapter
//! (`project/instrukt/spec/feature/company/inbound-mail-answering`,
//! `project/instrukt/spec/feature/runner/mcp-access`).
//!
//! Translates provider-neutral bounded field mappings from `company.yaml`
//! `email_responders.<key>.tools` into real `instrukt_runner::mcp::call`
//! invocations using strictly the company's declared service `login`.

use instrukt_core::config::{
    Configuration, EmailResponderConfig, LayerKind, McpServer, SecretSource, SpeakerLogin,
    resolve_secret_from,
};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::CallMeter;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::_sanitize::RawInboundEmail;

/// Result of polling one page of inbound messages from a mailbox MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedMailboxPage {
    pub messages: Vec<RawInboundEmail>,
    pub next_cursor: Option<String>,
}

/// Guest-bound draft creation request materialized outside the jail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateDraftRequest<'a> {
    pub mailbox: &'a str,
    pub thread_id: &'a str,
    pub in_reply_to: &'a str,
    pub to: &'a str,
    pub subject: &'a str,
    pub body: &'a str,
    pub idempotency_key: &'a str,
}

/// Guest-bound deterministic send request materialized outside the jail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendDraftRequest<'a> {
    pub mailbox: &'a str,
    pub draft_id: &'a str,
    pub thread_id: &'a str,
    pub idempotency_key: &'a str,
}

/// Deterministic out-of-jail mailbox MCP boundary.
pub trait MailboxMcpPort: Send + Sync {
    fn list_messages(
        &self,
        home: &Home,
        company: &ProjectSlug,
        responder: &EmailResponderConfig,
        cursor: Option<&str>,
        meter: &CallMeter,
    ) -> Result<ListedMailboxPage, String>;

    fn create_reply_draft(
        &self,
        home: &Home,
        company: &ProjectSlug,
        responder: &EmailResponderConfig,
        req: &CreateDraftRequest<'_>,
        meter: &CallMeter,
    ) -> Result<String, String>;

    fn send_draft(
        &self,
        home: &Home,
        company: &ProjectSlug,
        responder: &EmailResponderConfig,
        req: &SendDraftRequest<'_>,
        meter: &CallMeter,
    ) -> Result<(), String>;
}

/// Computes a deterministic idempotency key for a `(company, mailbox, message, op)` tuple,
/// independent of the responder configuration map key so renaming a responder key
/// never produces duplicate drafts or sends for the same mailbox message (`SC-1`).
pub fn idempotency_key(
    company: &ProjectSlug,
    mailbox: &str,
    provider_message_id: &str,
    op: &str,
) -> String {
    let mut hasher = Sha256::new();
    for part in [
        company.as_str(),
        &mailbox.trim().to_lowercase(),
        provider_message_id.trim(),
        op,
    ] {
        hasher.update(part.as_bytes());
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    format!("er-{op}-{}", hex::encode(&digest[..16]))
}

/// Production mailbox MCP client backed directly by `instrukt_runner::mcp::call`.
#[derive(Debug, Default)]
pub struct CompanyMailboxMcp;

fn load_company_mailbox_server(
    home: &Home,
    company: &ProjectSlug,
    server: &ProjectSlug,
) -> Result<(McpServer, Option<String>, instrukt_runner::mcp::Scrub), String> {
    let config = Configuration::load_company(home, company)
        .map_err(|e| format!("company configuration unavailable: {e}"))?;
    let servers = config
        .mcp_servers(LayerKind::Company)
        .map_err(|e| format!("company MCP configuration unavailable: {e}"))?;
    let Some(declared) = servers.get(server) else {
        return Err(format!(
            "MCP server `{server}` is not declared for company `{company}`"
        ));
    };
    let (authorization, scrub) = match declared.login.as_deref() {
        Some(reference) => {
            let raw = resolve_secret_from(home, &SecretSource::Company(company.clone()), reference)
                .map_err(|_| format!("MCP server `{server}` company login is unavailable"))?;
            let trimmed = raw.trim().to_owned();
            if trimmed.is_empty() {
                return Err(format!("MCP server `{server}` company login is blank"));
            }
            let scrub = instrukt_runner::mcp::Scrub::for_secret(
                format!("[{server} login]"),
                trimmed.clone(),
            );
            (Some(trimmed), scrub)
        }
        None => {
            if declared.speaker_login == SpeakerLogin::SignIn || declared.sign_in.is_some() {
                return Err(format!(
                    "MCP server `{server}` requires interactive user sign-in with no company `login`"
                ));
            }
            if declared.credential.is_some() {
                return Err(format!(
                    "MCP server `{server}` uses member-scoped credentials with no company `login`"
                ));
            }
            (None, instrukt_runner::mcp::Scrub::default())
        }
    };
    Ok((declared.clone(), authorization, scrub))
}

/// Unwraps standard MCP `CallToolResult` payloads (`structuredContent` or
/// `content[0].text` JSON) or returns a plain JSON object directly.
fn unwrap_mcp_json_payload(value: Value) -> Result<Value, String> {
    if let Some(obj) = value.as_object() {
        if let Some(structured) = obj.get("structuredContent").filter(|v| !v.is_null()) {
            return Ok(structured.clone());
        }
        if let Some(content) = obj.get("content").and_then(Value::as_array) {
            for item in content {
                if let Some(text) = item.get("text").and_then(Value::as_str)
                    && let Ok(parsed) = serde_json::from_str::<Value>(text)
                {
                    return Ok(parsed);
                }
            }
        }
    }
    Ok(value)
}

fn invoke_mcp(
    home: &Home,
    company: &ProjectSlug,
    server: &ProjectSlug,
    tool: &str,
    args: Value,
    meter: &CallMeter,
    caller: &str,
) -> Result<Value, String> {
    let (declared, authorization, scrub) = load_company_mailbox_server(home, company, server)?;
    let target = instrukt_runner::mcp::Target {
        name: declared.name.as_str(),
        url: &declared.url,
        authorization: authorization.as_deref(),
        meter: Some(meter),
        caller,
    };
    match instrukt_runner::mcp::call(&target, tool, args) {
        Ok(value) => unwrap_mcp_json_payload(scrub.json(value)),
        Err(err) => Err(scrub.text(&format!("mailbox MCP `{server}/{tool}` failed: {err}"))),
    }
}

impl MailboxMcpPort for CompanyMailboxMcp {
    fn list_messages(
        &self,
        home: &Home,
        company: &ProjectSlug,
        responder: &EmailResponderConfig,
        cursor: Option<&str>,
        meter: &CallMeter,
    ) -> Result<ListedMailboxPage, String> {
        let cfg = &responder.tools.list;
        let mut args = Map::new();
        args.insert(
            cfg.mailbox_arg.clone(),
            Value::String(responder.mailbox.clone()),
        );
        if let Some(c) = cursor {
            args.insert(cfg.cursor_arg.clone(), Value::String(c.to_owned()));
        }
        let payload = invoke_mcp(
            home,
            company,
            &responder.server,
            &cfg.name,
            Value::Object(args),
            meter,
            "email_responder.mcp.list",
        )?;
        let Some(root) = payload.as_object() else {
            return Err("mailbox MCP list response must be a JSON object".into());
        };
        let next_cursor = root
            .get(&cfg.cursor_field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let raw_items = root
            .get(&cfg.messages_field)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let mut messages = Vec::with_capacity(raw_items.len());
        for item in raw_items {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let id = obj
                .get(&cfg.id_field)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let thread_id = obj
                .get(&cfg.thread_id_field)
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_owned();
            let from = obj
                .get(&cfg.from_field)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let subject = obj
                .get(&cfg.subject_field)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let text = obj
                .get(&cfg.text_field)
                .and_then(Value::as_str)
                .map(str::to_owned);
            let html = obj
                .get(&cfg.html_field)
                .and_then(Value::as_str)
                .map(str::to_owned);
            let received_at = obj
                .get(&cfg.received_at_field)
                .and_then(Value::as_str)
                .map(str::to_owned);
            let attachment_count = match obj.get(&cfg.attachments_field) {
                Some(Value::Array(arr)) => arr.len(),
                Some(Value::Number(n)) => usize::try_from(n.as_u64().unwrap_or(0)).unwrap_or(0),
                _ => 0,
            };
            let mut headers = std::collections::BTreeMap::new();
            match obj.get(&cfg.headers_field) {
                Some(Value::Object(map)) => {
                    for (k, v) in map {
                        if let Some(text) = v.as_str() {
                            headers.insert(k.to_ascii_lowercase(), text.to_owned());
                        }
                    }
                }
                Some(Value::Array(items)) => {
                    for entry in items {
                        if let Some(m) = entry.as_object()
                            && let Some(name) = m
                                .get("name")
                                .or_else(|| m.get("key"))
                                .and_then(Value::as_str)
                            && let Some(val) = m.get("value").and_then(Value::as_str)
                        {
                            headers.insert(name.to_ascii_lowercase(), val.to_owned());
                        }
                    }
                }
                _ => {}
            }
            let auto_submitted = obj
                .get(&cfg.auto_submitted_field)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            messages.push(RawInboundEmail {
                id,
                thread_id,
                from,
                subject,
                text,
                html,
                received_at,
                attachment_count,
                headers,
                auto_submitted,
            });
        }
        Ok(ListedMailboxPage {
            messages,
            next_cursor,
        })
    }

    fn create_reply_draft(
        &self,
        home: &Home,
        company: &ProjectSlug,
        responder: &EmailResponderConfig,
        req: &CreateDraftRequest<'_>,
        meter: &CallMeter,
    ) -> Result<String, String> {
        let cfg = &responder.tools.draft;
        let mut args = Map::new();
        args.insert(
            cfg.mailbox_arg.clone(),
            Value::String(req.mailbox.to_owned()),
        );
        args.insert(
            cfg.thread_id_arg.clone(),
            Value::String(req.thread_id.to_owned()),
        );
        args.insert(
            cfg.in_reply_to_arg.clone(),
            Value::String(req.in_reply_to.to_owned()),
        );
        args.insert(cfg.to_arg.clone(), Value::String(req.to.to_owned()));
        args.insert(
            cfg.subject_arg.clone(),
            Value::String(req.subject.to_owned()),
        );
        args.insert(cfg.body_arg.clone(), Value::String(req.body.to_owned()));
        if let Some(key_arg) = cfg.idempotency_key_arg.as_deref() {
            args.insert(
                key_arg.to_owned(),
                Value::String(req.idempotency_key.to_owned()),
            );
        }
        let payload = invoke_mcp(
            home,
            company,
            &responder.server,
            &cfg.name,
            Value::Object(args),
            meter,
            "email_responder.mcp.draft",
        )?;
        let draft_id = payload
            .as_object()
            .and_then(|o| o.get(&cfg.draft_id_field))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                format!(
                    "mailbox MCP draft response did not include non-empty `{}`",
                    cfg.draft_id_field
                )
            })?;
        Ok(draft_id.to_owned())
    }

    fn send_draft(
        &self,
        home: &Home,
        company: &ProjectSlug,
        responder: &EmailResponderConfig,
        req: &SendDraftRequest<'_>,
        meter: &CallMeter,
    ) -> Result<(), String> {
        let Some(cfg) = responder.tools.send.as_ref() else {
            return Err(format!(
                "responder `{}` has no `tools.send` configured for out-of-jail sending",
                responder.key
            ));
        };
        let mut args = Map::new();
        args.insert(
            cfg.mailbox_arg.clone(),
            Value::String(req.mailbox.to_owned()),
        );
        args.insert(
            cfg.draft_id_arg.clone(),
            Value::String(req.draft_id.to_owned()),
        );
        if let Some(thread_arg) = cfg.thread_id_arg.as_deref() {
            args.insert(
                thread_arg.to_owned(),
                Value::String(req.thread_id.to_owned()),
            );
        }
        if let Some(key_arg) = cfg.idempotency_key_arg.as_deref() {
            args.insert(
                key_arg.to_owned(),
                Value::String(req.idempotency_key.to_owned()),
            );
        }
        let _ = invoke_mcp(
            home,
            company,
            &responder.server,
            &cfg.name,
            Value::Object(args),
            meter,
            "email_responder.mcp.send",
        )?;
        Ok(())
    }
}
