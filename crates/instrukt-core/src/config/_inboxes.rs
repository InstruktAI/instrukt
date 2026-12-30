//! Per-company push-triggered shared-mailbox intake configuration (`inboxes` in
//! `company.yaml`, `project/instrukt/spec/feature/company/mail-arrival-events`).
//!
//! Declares dedicated shared company mailboxes (never personal member mailboxes)
//! that receive push notifications via a verified company webhook and emit
//! provider-neutral `company.mail.received` events without periodic mailbox scans.

use std::collections::{BTreeMap, BTreeSet};

use serde_yaml_ng::Value;

use crate::event_type::TypePattern;
use crate::ids::ProjectSlug;

use super::_error::FindingKind;
use super::_interpolate::{join, key_text};
use super::_schema::KeyFinding;
use super::{ConfigError, Finding};

fn finding(key: &str, kind: FindingKind, message: impl Into<String>) -> KeyFinding {
    KeyFinding::new(key, kind, message.into())
}

/// Canonical top-level key in `company.yaml`.
pub const INBOXES_KEY: &str = "inboxes";

/// Default Gmail label IDs watched and synced when `label_ids` is omitted.
pub const DEFAULT_INBOX_LABEL_IDS: &[&str] = &["INBOX"];

/// Canonical company event emitted per arrived message.
pub const COMPANY_MAIL_RECEIVED_EVENT: &str = "company.mail.received";

/// Whether `key` belongs to the `inboxes` section.
pub(super) fn is_inboxes_key(key: &str) -> bool {
    key == INBOXES_KEY || key.starts_with("inboxes.")
}

/// Whether `finding` withholds only `inboxes` admission on a company home.
pub fn withholds_inboxes(finding: &Finding) -> bool {
    is_inboxes_key(&finding.key)
}

/// Supported shared-mailbox provider kind (closed enum for provider-independent intake).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxProvider {
    GoogleWorkspace,
}

impl InboxProvider {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "google_workspace" => Some(Self::GoogleWorkspace),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GoogleWorkspace => "google_workspace",
        }
    }
}

/// Company OAuth client secret references (`${NAME}`) for a declared inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxClientRef {
    pub id: String,
    pub secret: String,
}

/// Admitted configuration for one push-triggered shared company inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyInboxConfig {
    pub key: ProjectSlug,
    pub provider: InboxProvider,
    pub address: String,
    pub enabled: bool,
    pub webhook: String,
    pub topic: String,
    pub client: InboxClientRef,
    pub label_ids: Vec<String>,
}

fn invalid(key: &str, message: &str) -> ConfigError {
    ConfigError::InvalidValue {
        key: key.to_owned(),
        message: message.to_owned(),
    }
}

fn is_valid_email(raw: &str) -> bool {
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

fn is_valid_pubsub_topic(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("projects/") else {
        return false;
    };
    let Some((project, topic)) = rest.split_once("/topics/") else {
        return false;
    };
    !project.is_empty()
        && !topic.is_empty()
        && !project.contains('/')
        && !topic.contains('/')
        && project
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        && topic
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '+' | '%'))
}

fn is_secret_ref(raw: &str) -> bool {
    super::is_secret_reference(raw)
}

/// Structural validation of `company.yaml`'s optional `inboxes` map.
pub(super) fn check_inboxes(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(inboxes) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of inbox keys to shared-mailbox configurations",
        ));
        return;
    };
    let mut seen_addresses: BTreeSet<String> = BTreeSet::new();
    for (key, entry) in inboxes {
        let key_str = key_text(key);
        let at = join(path, &key_str);
        if ProjectSlug::parse(&key_str).is_err() {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                "an inbox key follows the grammar of a project slug",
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
        for required in ["provider", "address", "webhook", "topic", "client"] {
            if !fields.contains_key(required) {
                out.push(finding(
                    &join(&at, required),
                    FindingKind::Missing,
                    format!("missing required inbox field `{required}`"),
                ));
            }
        }
        for (field, val) in fields {
            let field_name = key_text(field);
            let field_at = join(&at, &field_name);
            match field_name.as_str() {
                "provider" => {
                    if !val
                        .as_str()
                        .is_some_and(|raw| InboxProvider::parse(raw).is_some())
                    {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "unsupported inbox provider (expected `google_workspace`)",
                        ));
                    }
                }
                "address" => match val.as_str() {
                    Some(addr) if is_valid_email(addr) => {
                        let normalized = addr.trim().to_lowercase();
                        if !seen_addresses.insert(normalized) {
                            out.push(finding(
                                &field_at,
                                FindingKind::InvalidValue,
                                "duplicate shared inbox address across `inboxes` entries",
                            ));
                        }
                    }
                    _ => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        "expected a single shared company email address",
                    )),
                },
                "enabled" => {
                    if !val.is_bool() {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected true or false",
                        ));
                    }
                }
                "webhook" => {
                    if !val
                        .as_str()
                        .is_some_and(super::_webhooks::webhook_domain)
                    {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected a valid webhook domain matching [a-z][a-z0-9_]*",
                        ));
                    }
                }
                "topic" => {
                    if !val.as_str().is_some_and(is_valid_pubsub_topic) {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected a GCP Pub/Sub topic resource `projects/<project>/topics/<topic>`",
                        ));
                    }
                }
                "client" => check_client(val, &field_at, out),
                "label_ids" => match val.as_sequence() {
                    Some(items) if !items.is_empty() => {
                        for (idx, item) in items.iter().enumerate() {
                            if !item.as_str().is_some_and(|s| !s.trim().is_empty()) {
                                out.push(finding(
                                    &format!("{field_at}[{idx}]"),
                                    FindingKind::InvalidValue,
                                    "expected a non-empty Gmail label ID string",
                                ));
                            }
                        }
                    }
                    _ => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        "expected a non-empty list of label IDs (for example `[\"INBOX\"]`)",
                    )),
                },
                _ => out.push(finding(
                    &field_at,
                    FindingKind::UnknownKey,
                    "unknown key in `inboxes` entry; expected provider, address, enabled, webhook, topic, client, or label_ids",
                )),
            }
        }
    }
}

fn check_client(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(fields) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping with `id` and `secret` `${NAME}` references",
        ));
        return;
    };
    for required in ["id", "secret"] {
        if !fields.contains_key(required) {
            out.push(finding(
                &join(path, required),
                FindingKind::Missing,
                format!("missing required `{required}` `${{NAME}}` secret reference"),
            ));
        }
    }
    for (field, val) in fields {
        let name = key_text(field);
        let at = join(path, &name);
        match name.as_str() {
            "id" | "secret" => {
                if !val.as_str().is_some_and(is_secret_ref) {
                    out.push(finding(
                        &at,
                        FindingKind::InvalidValue,
                        "expected an exact `${NAME}` secret reference; literal credentials are forbidden",
                    ));
                }
            }
            _ => out.push(finding(
                &at,
                FindingKind::UnknownKey,
                "unknown key in inbox `client`; expected `id` and `secret`",
            )),
        }
    }
}

/// Cross-field validation of `inboxes` against `members`, `webhooks`, and
/// `procedures` in the same `company.yaml`.
pub(super) fn check_inboxes_references(
    company: &ProjectSlug,
    value: &Value,
    out: &mut Vec<KeyFinding>,
) {
    let Some(inboxes) = value.get(INBOXES_KEY).and_then(Value::as_mapping) else {
        return;
    };
    let member_emails: BTreeSet<String> = value
        .get("members")
        .and_then(Value::as_mapping)
        .into_iter()
        .flatten()
        .filter_map(|(_, m)| m.get("email").and_then(Value::as_str))
        .map(|s| s.trim().to_lowercase())
        .collect();

    let webhooks = value.get("webhooks").and_then(Value::as_mapping);
    let has_enabled_mail_subscriber = value
        .get("procedures")
        .and_then(Value::as_mapping)
        .is_some_and(|procs| {
            procs.values().any(|entry| {
                let enabled = entry
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                enabled
                    && entry
                        .get("subscriptions")
                        .and_then(Value::as_sequence)
                        .is_some_and(|subs| {
                            subs.iter().any(|s| {
                                s.as_str()
                                    .and_then(|pat| TypePattern::parse(pat).ok())
                                    .is_some_and(|pat| pat.matches(COMPANY_MAIL_RECEIVED_EVENT))
                            })
                        })
            })
        });

    for (key, entry) in inboxes {
        let key_str = key_text(key);
        let at = join(INBOXES_KEY, &key_str);
        if let Some(addr) = entry.get("address").and_then(Value::as_str)
            && member_emails.contains(&addr.trim().to_lowercase())
        {
            out.push(finding(
                &join(&at, "address"),
                FindingKind::InvalidValue,
                "inbox address belongs to a company member; personal employee mailboxes are out of scope for `inboxes`",
            ));
        }
        if let Some(domain) = entry.get("webhook").and_then(Value::as_str) {
            let webhook_entry = webhooks.and_then(|m| m.get(Value::String(domain.to_owned())));
            match webhook_entry {
                None => out.push(finding(
                    &join(&at, "webhook"),
                    FindingKind::InvalidValue,
                    format!(
                        "company `{company}` inboxes.{key_str}.webhook `{domain}` is not declared under `webhooks`"
                    ),
                )),
                Some(wh) => {
                    let verify = wh.get("verify").and_then(Value::as_str).unwrap_or("native");
                    if verify != "google-pubsub" {
                        out.push(finding(
                            &join(&at, "webhook"),
                            FindingKind::InvalidValue,
                            format!(
                                "company `{company}` inboxes.{key_str}.webhook `{domain}` uses `verify: {verify}`; `google_workspace` requires `verify: google-pubsub`"
                            ),
                        ));
                    }
                }
            }
        }
        let enabled = entry
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if enabled && !has_enabled_mail_subscriber {
            out.push(finding(
                &join(&at, "enabled"),
                FindingKind::InvalidValue,
                format!(
                    "company `{company}` inboxes.{key_str} is enabled with no enabled `procedures.<key>` subscribing to `{COMPANY_MAIL_RECEIVED_EVENT}`; enable a subscribing procedure before enabling the inbox"
                ),
            ));
        }
    }
}

/// Validates that secret references declared by `inboxes.<key>.client` exist
/// and are non-blank in the company home's `secrets.env`.
pub(super) fn check_inboxes_secrets(
    secrets: &super::_secrets::SecretSnapshot,
    company: &ProjectSlug,
    value: &Value,
    out: &mut Vec<KeyFinding>,
) {
    let Some(inboxes) = value.get(INBOXES_KEY).and_then(Value::as_mapping) else {
        return;
    };
    for (key, entry) in inboxes {
        let key_str = key_text(key);
        let at = join(INBOXES_KEY, &key_str);
        let Some(client) = entry.get("client").and_then(Value::as_mapping) else {
            continue;
        };
        for field in ["id", "secret"] {
            let Some(reference) = client
                .get(Value::String(field.to_owned()))
                .and_then(Value::as_str)
                .filter(|r| is_secret_ref(r))
            else {
                continue;
            };
            let field_at = join(&join(&at, "client"), field);
            if let Err(error) = secrets.resolve(reference) {
                out.push(finding(
                    &field_at,
                    FindingKind::UnresolvedReference,
                    format!("company {company}: {error}"),
                ));
            }
        }
    }
}

/// Redacts any literal credential values mistakenly placed under `inboxes.<key>.client`.
pub(super) fn redact(value: &mut Value) {
    let Some(inboxes) = value.get_mut(INBOXES_KEY).and_then(Value::as_mapping_mut) else {
        return;
    };
    for entry in inboxes.values_mut() {
        let Some(client) = entry.get_mut("client").and_then(Value::as_mapping_mut) else {
            continue;
        };
        for field in ["id", "secret"] {
            if let Some(val) = client.get_mut(Value::String(field.to_owned()))
                && !val.as_str().is_some_and(is_secret_ref)
            {
                *val = Value::String("[redacted]".into());
            }
        }
    }
}

/// Parses a validated `inboxes` map from `company.yaml`, sorted by inbox key.
pub(super) fn parse_inboxes(raw: Option<&Value>) -> Result<Vec<CompanyInboxConfig>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut findings = Vec::new();
    check_inboxes(raw, INBOXES_KEY, &mut findings);
    if let Some(first) = findings.first() {
        return Err(invalid(&first.key, &first.message));
    }
    let mut by_key: BTreeMap<String, CompanyInboxConfig> = BTreeMap::new();
    for (key, entry) in raw.as_mapping().into_iter().flatten() {
        let key_str = key_text(key);
        let slug = ProjectSlug::parse(&key_str)
            .map_err(|e| invalid(&join(INBOXES_KEY, &key_str), &e.to_string()))?;
        let provider_raw = entry
            .get("provider")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(&join(INBOXES_KEY, &join(&key_str, "provider")), "missing"))?;
        let provider = InboxProvider::parse(provider_raw).ok_or_else(|| {
            invalid(
                &join(INBOXES_KEY, &join(&key_str, "provider")),
                "unsupported inbox provider",
            )
        })?;
        let address = entry
            .get("address")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(&join(INBOXES_KEY, &join(&key_str, "address")), "missing"))?
            .trim()
            .to_lowercase();
        let enabled = entry
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let webhook = entry
            .get("webhook")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(&join(INBOXES_KEY, &join(&key_str, "webhook")), "missing"))?
            .to_owned();
        let topic = entry
            .get("topic")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(&join(INBOXES_KEY, &join(&key_str, "topic")), "missing"))?
            .trim()
            .to_owned();
        let client_map = entry
            .get("client")
            .and_then(Value::as_mapping)
            .ok_or_else(|| invalid(&join(INBOXES_KEY, &join(&key_str, "client")), "missing"))?;
        let client_id = client_map
            .get(Value::String("id".to_owned()))
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(&join(INBOXES_KEY, &join(&key_str, "client.id")), "missing"))?
            .to_owned();
        let client_secret = client_map
            .get(Value::String("secret".to_owned()))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                invalid(
                    &join(INBOXES_KEY, &join(&key_str, "client.secret")),
                    "missing",
                )
            })?
            .to_owned();
        let label_ids = match entry.get("label_ids").and_then(Value::as_sequence) {
            Some(items) => items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_owned()))
                .collect(),
            None => DEFAULT_INBOX_LABEL_IDS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        };
        by_key.insert(
            key_str,
            CompanyInboxConfig {
                key: slug,
                provider,
                address,
                enabled,
                webhook,
                topic,
                client: InboxClientRef {
                    id: client_id,
                    secret: client_secret,
                },
                label_ids,
            },
        );
    }
    Ok(by_key.into_values().collect())
}

/// JSON Schema for `company.yaml`'s `inboxes` map.
pub(super) fn inboxes_schema() -> serde_json::Value {
    use super::_schema::NON_BLANK_PATTERN;
    serde_json::json!({
        "type": "object",
        "description": "Push-triggered shared company mailboxes emitting provider-neutral \
            `company.mail.received` events without periodic mailbox scans. Personal member \
            mailboxes are refused.",
        "propertyNames": {"type": "string", "pattern": "^[a-z][a-z0-9-]*$"},
        "additionalProperties": {
            "type": "object",
            "additionalProperties": false,
            "required": ["provider", "address", "webhook", "topic", "client"],
            "properties": {
                "provider": {
                    "type": "string",
                    "enum": ["google_workspace"],
                    "description": "Mailbox provider adapter."
                },
                "address": {
                    "type": "string",
                    "pattern": NON_BLANK_PATTERN,
                    "description": "Dedicated shared company mailbox address (must not match a personal member email)."
                },
                "enabled": {
                    "type": "boolean",
                    "default": false,
                    "description": "Whether push intake and watch renewal are active; defaults to false until authorized readiness."
                },
                "webhook": {
                    "type": "string",
                    "pattern": "^[a-z][a-z0-9_]*$",
                    "description": "Name of the declared `webhooks.<domain>` entry (`verify: google-pubsub`) receiving push notifications."
                },
                "topic": {
                    "type": "string",
                    "pattern": "^projects/[^/]+/topics/[^/]+$",
                    "description": "GCP Pub/Sub topic resource name registered with Gmail `users.watch`."
                },
                "client": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "secret"],
                    "properties": {
                        "id": {
                            "type": "string",
                            "pattern": "^\\$\\{[A-Za-z_][A-Za-z0-9_]*\\}$",
                            "description": "Company `secrets.env` `${NAME}` reference for the OAuth client ID."
                        },
                        "secret": {
                            "type": "string",
                            "pattern": "^\\$\\{[A-Za-z_][A-Za-z0-9_]*\\}$",
                            "description": "Company `secrets.env` `${NAME}` reference for the OAuth client secret."
                        }
                    }
                },
                "label_ids": {
                    "type": "array",
                    "minItems": 1,
                    "default": ["INBOX"],
                    "items": {"type": "string", "pattern": NON_BLANK_PATTERN},
                    "description": "Gmail label IDs to watch and filter on arrival (defaults to `[\"INBOX\"]`)."
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_google_workspace_inbox_defaulting_disabled() {
        let raw: Value = serde_yaml_ng::from_str(
            "invoices:\n  provider: google_workspace\n  address: Invoices@Example.com\n  webhook: mail\n  topic: projects/acme-prod/topics/gmail-invoices\n  client:\n    id: '${GMAIL_CLIENT_ID}'\n    secret: '${GMAIL_CLIENT_SECRET}'\n",
        )
        .unwrap();
        let parsed = parse_inboxes(Some(&raw)).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].key.as_str(), "invoices");
        assert_eq!(parsed[0].address, "invoices@example.com");
        assert!(!parsed[0].enabled);
        assert_eq!(parsed[0].label_ids, vec!["INBOX"]);
    }

    #[test]
    fn rejects_member_address_and_enabled_without_subscriber() {
        let doc: Value = serde_yaml_ng::from_str(
            "members:\n  alice:\n    email: alice@example.com\nwebhooks:\n  mail:\n    verify: native\n    secret: '${HOOK}'\ninboxes:\n  invoices:\n    provider: google_workspace\n    address: alice@example.com\n    enabled: true\n    webhook: mail\n    topic: projects/acme/topics/mail\n    client:\n      id: '${ID}'\n      secret: '${SECRET}'\n",
        )
        .unwrap();
        let company = ProjectSlug::parse("acme").unwrap();
        let mut findings = Vec::new();
        check_inboxes_references(&company, &doc, &mut findings);
        assert!(findings.iter().any(|f| f.key == "inboxes.invoices.address"));
        assert!(findings.iter().any(|f| f.key == "inboxes.invoices.webhook"));
        assert!(findings.iter().any(|f| f.key == "inboxes.invoices.enabled"));
    }
}
