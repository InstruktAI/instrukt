//! Per-company help-desk lifecycle configuration (`helpdesk` in `company.yaml`)
//! (`project/instrukt/spec/feature/runner/procedure-isolation`,
//! `project/instrukt/spec/feature/configuration/layered-configuration`).

use jiff::SignedDuration;
use serde_yaml_ng::Value;

use super::_error::{ConfigError, FindingKind};
use super::_interpolate::{join, key_text};
use super::_schema::KeyFinding;
use super::_thread_retention::{
    SpanRefusal, UNREPRESENTABLE_SPAN_REASON, WHOLE_UNIT_SPAN_GRAMMAR, parse_whole_unit_span,
};

/// Top-level `company.yaml` key for help-desk lifecycle settings.
pub const HELPDESK_KEY: &str = "helpdesk";

/// Default inactivity retention for help-desk conversations and turns (90 days).
pub const DEFAULT_HELPDESK_CONVERSATIONS_RETENTION_SECS: i64 = 90 * 24 * 60 * 60;

/// Default retention for raw help-desk tool-call audit steps (30 days).
pub const DEFAULT_HELPDESK_TOOL_STEPS_RETENTION_SECS: i64 = 30 * 24 * 60 * 60;

/// Default independent retention for verified-channel links (180 days).
pub const DEFAULT_HELPDESK_VERIFIED_LINKS_RETENTION_SECS: i64 = 180 * 24 * 60 * 60;

/// JSON Schema pattern for finite positive help-desk retention spans.
const RETENTION_SPAN_PATTERN: &str = "^[1-9][0-9]*[smhdw]$";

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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HelpdeskConfig {
    pub retention: HelpdeskRetentionConfig,
}

fn finding(key: &str, kind: FindingKind, message: impl Into<String>) -> KeyFinding {
    KeyFinding::new(key, kind, message)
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
    for key in map.keys() {
        let key_str = key_text(key);
        if key_str != "retention" {
            out.push(finding(
                &join(path, &key_str),
                FindingKind::UnknownKey,
                "unknown key in helpdesk",
            ));
        }
    }
    if let Some(retention) = map.get("retention") {
        check_retention(retention, &join(path, "retention"), out);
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
    let defaults = HelpdeskRetentionConfig::default();
    let Some(retention_map) = raw
        .as_mapping()
        .and_then(|m| m.get("retention"))
        .and_then(Value::as_mapping)
    else {
        return Ok(HelpdeskConfig::default());
    };
    let conversations = retention_map
        .get("conversations")
        .and_then(Value::as_str)
        .and_then(|s| parse_whole_unit_span(s).ok())
        .unwrap_or(defaults.conversations);
    let tool_steps = match retention_map
        .get("tool_steps")
        .and_then(Value::as_str)
        .and_then(|s| parse_whole_unit_span(s).ok())
    {
        Some(explicit) => explicit,
        // Clamp the shipped default when a company chooses a shorter
        // conversation retention window without overriding tool_steps.
        None => defaults.tool_steps.min(conversations),
    };
    let verified_links = retention_map
        .get("verified_links")
        .and_then(Value::as_str)
        .and_then(|s| parse_whole_unit_span(s).ok())
        .unwrap_or(defaults.verified_links);

    Ok(HelpdeskConfig {
        retention: HelpdeskRetentionConfig {
            conversations,
            tool_steps,
            verified_links,
        },
    })
}

/// Editor JSON Schema for `company.yaml`'s optional `helpdesk` block.
pub(super) fn helpdesk_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "retention": {
                "type": "object",
                "additionalProperties": false,
                "description": "Tiered automatic retention windows for state/helpdesk.db.",
                "properties": {
                    "conversations": {
                        "type": "string",
                        "pattern": RETENTION_SPAN_PATTERN,
                        "default": "90d",
                        "description": "Inactivity window after last conversation activity before conversations and turns are pruned (whole-unit duration such as 90d)."
                    },
                    "tool_steps": {
                        "type": "string",
                        "pattern": RETENTION_SPAN_PATTERN,
                        "default": "30d",
                        "description": "Retention window for raw audited tool-call payloads in helpdesk_steps; must not exceed conversations (default 30d)."
                    },
                    "verified_links": {
                        "type": "string",
                        "pattern": RETENTION_SPAN_PATTERN,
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
        // Unset tool_steps clamps to shorter conversations window.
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
