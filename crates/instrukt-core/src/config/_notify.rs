//! Global `runner.notify` configuration (`anomaly-notification`, `layered-configuration`):
//! `'off'`, a shell command string, or a company-connector destination mapping
//! `{company, connector, target}` reusing the company home's declared connector
//! credentials and target resolution (`project/instrukt/principle/one-home-per-concern`).

use serde_json::json;
use serde_yaml_ng::Value;

use super::_error::{ConfigError, FindingKind};
use super::_interpolate::{join, key_text};
use super::_schema::{KeyFinding, non_blank_pattern};
use crate::ids::ProjectSlug;

const REQUIRED_KEYS: [&str; 3] = ["company", "connector", "target"];

/// A company-connector operator alert destination configured under `runner.notify`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorNotify {
    pub company: ProjectSlug,
    pub connector: ProjectSlug,
    pub target: String,
}

/// How the runner reports anomalies and standing-agent alerts (`runner.notify`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notify {
    /// `off`: no notification.
    Off,
    /// A configured command template, unexpanded.
    Command(String),
    /// A company-connector destination reusing that company's connector credentials.
    Connector(ConnectorNotify),
    /// Unset: the selected runtime's own notification capability.
    RuntimeDefault,
}

/// Validate a connector target string: configuration enforces single-line
/// text safety, while `instrukt_connector::TargetSpec::parse` owns the target
/// grammar (`<email>`, `#<channel>`, or conversation id).
fn validate_target(raw: &str) -> Result<String, String> {
    if raw.chars().any(char::is_control) {
        return Err("target must be a single line without control characters".into());
    }
    instrukt_connector::TargetSpec::parse(raw).map_err(|error| error.to_string())?;
    Ok(raw.trim().to_owned())
}

/// Validate `runner.notify` against the union shape (`'off'`, nonempty command
/// string, or strict `{company, connector, target}` mapping).
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    match value {
        Value::String(text) => {
            if text.trim().is_empty() {
                out.push(KeyFinding::new(
                    path,
                    FindingKind::InvalidValue,
                    "expected `off`, a nonempty shell command, or a `{company, connector, target}` mapping",
                ));
            }
        }
        Value::Mapping(map) => {
            for required in REQUIRED_KEYS {
                if !map.contains_key(required) {
                    out.push(KeyFinding::new(
                        &join(path, required),
                        FindingKind::Missing,
                        "missing",
                    ));
                }
            }
            for (key, child) in map {
                let Some(name) = key.as_str() else {
                    out.push(KeyFinding::new(
                        &join(path, &key_text(key)),
                        FindingKind::InvalidValue,
                        "keys must be strings",
                    ));
                    continue;
                };
                let child_path = join(path, name);
                match name {
                    "company" | "connector" => match child.as_str() {
                        Some(slug) => {
                            if let Err(err) = ProjectSlug::parse(slug) {
                                out.push(KeyFinding::new(
                                    &child_path,
                                    FindingKind::InvalidValue,
                                    err.to_string(),
                                ));
                            }
                        }
                        None => out.push(KeyFinding::new(
                            &child_path,
                            FindingKind::InvalidValue,
                            "expected a slug string",
                        )),
                    },
                    "target" => match child.as_str() {
                        Some(raw) => {
                            if let Err(message) = validate_target(raw) {
                                out.push(KeyFinding::new(
                                    &child_path,
                                    FindingKind::InvalidValue,
                                    message,
                                ));
                            }
                        }
                        None => out.push(KeyFinding::new(
                            &child_path,
                            FindingKind::InvalidValue,
                            "expected a nonempty target string (`<email>`, `#<channel>`, or conversation id)",
                        )),
                    },
                    _ => out.push(KeyFinding::new(
                        &child_path,
                        FindingKind::UnknownKey,
                        "unknown key",
                    )),
                }
            }
        }
        _ => out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected `off`, a nonempty shell command, or a `{company, connector, target}` mapping",
        )),
    }
}

/// Parse the effective `runner.notify` value into its typed [`Notify`] representation.
pub(super) fn parse_notify(value: Option<&Value>) -> Result<Notify, ConfigError> {
    let invalid = |key: &str, message: &str| ConfigError::InvalidValue {
        key: key.to_owned(),
        message: message.to_owned(),
    };
    match value {
        None | Some(Value::Null) => Ok(Notify::RuntimeDefault),
        Some(Value::String(text)) => {
            if text == "off" {
                Ok(Notify::Off)
            } else if text.trim().is_empty() {
                Err(invalid(
                    "runner.notify",
                    "expected `off`, a nonempty shell command, or a `{company, connector, target}` mapping",
                ))
            } else {
                Ok(Notify::Command(text.clone()))
            }
        }
        Some(Value::Mapping(map)) => {
            for (key, _) in map {
                let Some(name) = key.as_str() else {
                    return Err(invalid("runner.notify", "keys must be strings"));
                };
                if !REQUIRED_KEYS.contains(&name) {
                    return Err(invalid(&join("runner.notify", name), "unknown key"));
                }
            }
            let parse_slug = |field: &str| -> Result<ProjectSlug, ConfigError> {
                let path = join("runner.notify", field);
                let raw = map
                    .get(field)
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid(&path, "expected a slug string"))?;
                ProjectSlug::parse(raw).map_err(|err| invalid(&path, &err.to_string()))
            };
            let company = parse_slug("company")?;
            let connector = parse_slug("connector")?;
            let target_raw = map.get("target").and_then(Value::as_str).ok_or_else(|| {
                invalid("runner.notify.target", "expected a nonempty target string")
            })?;
            let target =
                validate_target(target_raw).map_err(|msg| invalid("runner.notify.target", &msg))?;
            Ok(Notify::Connector(ConnectorNotify {
                company,
                connector,
                target,
            }))
        }
        Some(_) => Err(invalid(
            "runner.notify",
            "expected `off`, a nonempty shell command, or a `{company, connector, target}` mapping",
        )),
    }
}

/// JSON Schema for global-only `runner.notify`.
pub(super) fn json_schema() -> serde_json::Value {
    let non_blank = non_blank_pattern();
    json!({
        "description": "How the runner reports unattended anomalies and standing-agent human waits: `off`, a shell command string, or a `{company, connector, target}` mapping reusing a company home's declared connector.",
        "anyOf": [
            {
                "const": "off",
                "description": "Disable runner anomaly and operator-alert notifications."
            },
            {
                "type": "string",
                "pattern": non_blank,
                "description": "Shell command receiving the alert reference and optional deep link as positional arguments."
            },
            {
                "type": "object",
                "description": "Company-connector alert destination reusing that company home's declared connector credentials and target resolution.",
                "properties": {
                    "company": {
                        "type": "string",
                        "description": "Company home key (`~/.instrukt/companies/<company>/`)."
                    },
                    "connector": {
                        "type": "string",
                        "description": "Declared connector name in that company's `company.yaml` (for example `slack`)."
                    },
                    "target": {
                        "type": "string",
                        "pattern": non_blank,
                        "description": "Connector target (`<email>`, `#<channel>`, or raw conversation id)."
                    }
                },
                "required": ["company", "connector", "target"],
                "additionalProperties": false
            }
        ]
    })
}

#[cfg(test)]
mod tests {
    use serde_yaml_ng::Value;

    use super::{ConnectorNotify, Notify, check, parse_notify};
    use crate::ids::ProjectSlug;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn absent_notify_defaults_to_runtime_default() {
        assert_eq!(parse_notify(None).unwrap(), Notify::RuntimeDefault);
    }

    #[test]
    fn off_string_disables_notify() {
        assert_eq!(parse_notify(Some(&yaml("'off'"))).unwrap(), Notify::Off);
    }

    #[test]
    fn command_string_parses_as_shell_notify() {
        assert_eq!(
            parse_notify(Some(&yaml("'notify-send'"))).unwrap(),
            Notify::Command("notify-send".into())
        );
    }

    #[test]
    fn connector_mapping_parses_with_company_connector_and_target() {
        assert_eq!(
            parse_notify(Some(&yaml(
                "company: acme\nconnector: slack\ntarget: operator@example.test\n"
            )))
            .unwrap(),
            Notify::Connector(ConnectorNotify {
                company: ProjectSlug::parse("acme").unwrap(),
                connector: ProjectSlug::parse("slack").unwrap(),
                target: "operator@example.test".into(),
            })
        );
    }

    #[test]
    fn connector_target_delegates_opaque_at_syntax_to_target_spec() {
        assert_eq!(
            parse_notify(Some(&yaml(
                "company: acme\nconnector: slack\ntarget: 'foo@'\n"
            )))
            .unwrap(),
            Notify::Connector(ConnectorNotify {
                company: ProjectSlug::parse("acme").unwrap(),
                connector: ProjectSlug::parse("slack").unwrap(),
                target: "foo@".into(),
            })
        );
    }

    fn assert_rejected(bad: &str) {
        let value = yaml(bad);
        let mut findings = Vec::new();
        check(&value, "runner.notify", &mut findings);
        assert!(!findings.is_empty());
        assert!(parse_notify(Some(&value)).is_err());
    }

    #[test]
    fn blank_string_notify_is_rejected() {
        assert_rejected("'   '");
    }

    #[test]
    fn non_string_non_mapping_notify_is_rejected() {
        assert_rejected("true");
    }

    #[test]
    fn connector_mapping_missing_required_key_is_rejected() {
        assert_rejected("company: acme\nconnector: slack\n");
    }

    #[test]
    fn connector_mapping_with_unknown_key_is_rejected() {
        assert_rejected(
            "company: acme\nconnector: slack\ntarget: operator@example.test\nextra: true\n",
        );
    }

    #[test]
    fn connector_mapping_with_invalid_slug_is_rejected() {
        assert_rejected("company: ../bad\nconnector: slack\ntarget: operator@example.test\n");
    }

    #[test]
    fn connector_target_with_control_character_is_rejected() {
        assert_rejected("company: acme\nconnector: slack\ntarget: \"line1\\nline2\"\n");
    }

    #[test]
    fn connector_target_rejected_by_target_spec_is_rejected() {
        assert_rejected("company: acme\nconnector: slack\ntarget: '#'\n");
    }
}
