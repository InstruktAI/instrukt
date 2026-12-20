//! Provider-neutral transactional email template resolution and local rendering
//! (`project/instrukt/spec/feature/company/mail-delivery`).
//!
//! Resolution order:
//! 1. Committed `email-templates/<name>.yaml` in the target company home
//!    repository at the pinned `AdmittedCompany.committed_head` (rejecting
//!    symlinks, gitlinks, and malformed files — never silently falling back).
//! 2. Shipped default template embedded in `instrukt-company` (when the
//!    company home holds no override).
//! 3. Fail closed locally before opening any SMTP connection.

use std::collections::BTreeMap;

use instrukt_core::config::{AdmittedCompany, committed_tree_blob, has_control_chars};
use minijinja::{AutoEscape, Environment, Error as JinjaError, ErrorKind, UndefinedBehavior};
use serde::Deserialize;

use super::{EMAIL_TEMPLATES_DIR, MailError, TemplateSource};

const MAX_TEMPLATE_NAME_LEN: usize = 64;
const RENDER_FUEL_LIMIT: u64 = 10_000;

const SHIPPED_VERIFICATION_YAML: &str = include_str!("templates/verification.yaml");
const SHIPPED_NOTIFICATION_YAML: &str = include_str!("templates/notification.yaml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TemplateDocument {
    subject: String,
    text: String,
    #[serde(default)]
    html: Option<String>,
}

pub(super) struct RenderedEmail {
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub source: Option<TemplateSource>,
}

/// Validates a template name: non-empty lowercase ASCII slug with digits,
/// hyphens, or underscores, never path separators or traversal segments.
pub(super) fn validate_template_name(name: &str) -> Result<(), MailError> {
    let bytes = name.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= MAX_TEMPLATE_NAME_LEN
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_');
    if !valid {
        return Err(MailError::InvalidInput {
            field: "template",
            detail: "template name must be a non-empty lowercase identifier (a-z, 0-9, `-`, `_`, max 64 chars)".into(),
        });
    }
    Ok(())
}

fn shipped_default(name: &str) -> Option<&'static str> {
    match name {
        "verification" => Some(SHIPPED_VERIFICATION_YAML),
        "notification" => Some(SHIPPED_NOTIFICATION_YAML),
        _ => None,
    }
}

fn escape_html_attr(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Validates that a URL used in a template link is a literal `https://` URL
/// without control characters. In HTML mode, escapes HTML-significant
/// characters (`&`, `<`, `>`, `"`, `'`) while preserving `https://` slashes
/// for email client compatibility.
fn safe_https_url_filter(
    state: &minijinja::State<'_, '_>,
    value: String,
) -> Result<minijinja::Value, JinjaError> {
    if has_control_chars(&value) {
        return Err(JinjaError::new(
            ErrorKind::InvalidOperation,
            "URL must not contain control characters",
        ));
    }
    let trimmed = value.trim();
    let parsed = url::Url::parse(trimmed).map_err(|_| {
        JinjaError::new(ErrorKind::InvalidOperation, "expected a valid https:// URL")
    })?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return Err(JinjaError::new(
            ErrorKind::InvalidOperation,
            "only https:// URLs with a host are permitted in template links",
        ));
    }
    if matches!(state.auto_escape(), AutoEscape::Html) {
        Ok(minijinja::Value::from_safe_string(escape_html_attr(
            trimmed,
        )))
    } else {
        Ok(minijinja::Value::from(trimmed.to_owned()))
    }
}

fn build_environment(escape_html: bool) -> Environment<'static> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_fuel(Some(RENDER_FUEL_LIMIT));
    env.set_auto_escape_callback(move |_| {
        if escape_html {
            AutoEscape::Html
        } else {
            AutoEscape::None
        }
    });
    env.add_filter("safe_https_url", safe_https_url_filter);
    env
}

fn json_to_jinja(value: &serde_json::Value) -> minijinja::Value {
    match value {
        serde_json::Value::Null => minijinja::Value::from(()),
        serde_json::Value::Bool(b) => minijinja::Value::from(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                minijinja::Value::from(i)
            } else if let Some(u) = n.as_u64() {
                minijinja::Value::from(u)
            } else if let Some(f) = n.as_f64() {
                minijinja::Value::from(f)
            } else {
                minijinja::Value::from(n.to_string())
            }
        }
        serde_json::Value::String(s) => minijinja::Value::from(s.as_str()),
        serde_json::Value::Array(items) => {
            minijinja::Value::from(items.iter().map(json_to_jinja).collect::<Vec<_>>())
        }
        serde_json::Value::Object(map) => {
            let entries: BTreeMap<String, minijinja::Value> = map
                .iter()
                .map(|(k, v)| (k.clone(), json_to_jinja(v)))
                .collect();
            minijinja::Value::from(entries)
        }
    }
}

fn variables_to_context(variables: &BTreeMap<String, serde_json::Value>) -> minijinja::Value {
    let entries: BTreeMap<String, minijinja::Value> = variables
        .iter()
        .map(|(k, v)| (k.clone(), json_to_jinja(v)))
        .collect();
    minijinja::Value::from(entries)
}

fn render_part(
    template_name: &str,
    part_label: &str,
    source: &str,
    variables: &BTreeMap<String, serde_json::Value>,
    escape_html: bool,
) -> Result<String, MailError> {
    let env = build_environment(escape_html);
    let tmpl = env
        .template_from_named_str(part_label, source)
        .map_err(|err| MailError::TemplateInvalid {
            name: template_name.to_owned(),
            detail: format!("invalid {part_label} template syntax: {err}"),
        })?;
    tmpl.render(variables_to_context(variables))
        .map_err(|err| MailError::TemplateRender {
            name: template_name.to_owned(),
            detail: format!("failed to render {part_label}: {err}"),
        })
}

fn parse_template_yaml(name: &str, raw: &str) -> Result<TemplateDocument, MailError> {
    let doc: TemplateDocument =
        serde_yaml_ng::from_str(raw).map_err(|err| MailError::TemplateInvalid {
            name: name.to_owned(),
            detail: format!("malformed template YAML: {err}"),
        })?;
    if doc.subject.trim().is_empty() {
        return Err(MailError::TemplateInvalid {
            name: name.to_owned(),
            detail: "template `subject` cannot be blank".into(),
        });
    }
    if doc.text.trim().is_empty() {
        return Err(MailError::TemplateInvalid {
            name: name.to_owned(),
            detail: "template `text` body cannot be blank".into(),
        });
    }
    if let Some(html) = doc.html.as_deref()
        && html.trim().is_empty()
    {
        return Err(MailError::TemplateInvalid {
            name: name.to_owned(),
            detail: "template `html` body, when present, cannot be blank".into(),
        });
    }
    Ok(doc)
}

/// Validates a direct email's subject and bodies without template expansion.
pub(super) fn validate_direct(
    subject: &str,
    text: &str,
    html: Option<&str>,
) -> Result<RenderedEmail, MailError> {
    validate_subject(subject)?;
    if text.trim().is_empty() {
        return Err(MailError::InvalidInput {
            field: "text",
            detail: "email text body cannot be blank".into(),
        });
    }
    if let Some(html_body) = html
        && html_body.trim().is_empty()
    {
        return Err(MailError::InvalidInput {
            field: "html",
            detail: "email HTML body, when present, cannot be blank".into(),
        });
    }
    Ok(RenderedEmail {
        subject: subject.trim().to_owned(),
        text: text.to_owned(),
        html: html.map(str::to_owned),
        source: None,
    })
}

pub(super) fn validate_subject(subject: &str) -> Result<(), MailError> {
    if has_control_chars(subject) {
        return Err(MailError::InvalidInput {
            field: "subject",
            detail: "subject must not contain control characters (such as CR or LF)".into(),
        });
    }
    if subject.trim().is_empty() {
        return Err(MailError::InvalidInput {
            field: "subject",
            detail: "subject cannot be blank".into(),
        });
    }
    Ok(())
}

/// Resolves and renders a named template for `company` using the company's
/// pinned admitted commit first and shipped defaults only on genuine absence.
pub(super) async fn resolve_and_render(
    company: &AdmittedCompany,
    name: &str,
    variables: &BTreeMap<String, serde_json::Value>,
    subject_override: Option<&str>,
) -> Result<RenderedEmail, MailError> {
    validate_template_name(name)?;
    if let Some(override_subject) = subject_override {
        validate_subject(override_subject)?;
    }

    let relative_path = format!("{EMAIL_TEMPLATES_DIR}/{name}.yaml");
    let loaded = if let Some(commit) = company.committed_head.clone() {
        let root = company.dir.clone();
        let path_for_git = relative_path.clone();
        let commit_for_git = commit.clone();
        let blob = tokio::task::spawn_blocking(move || {
            committed_tree_blob(&root, &commit_for_git, &path_for_git)
        })
        .await
        .map_err(|err| MailError::TemplateInvalid {
            name: name.to_owned(),
            detail: format!("failed to read committed company template: {err}"),
        })?
        .map_err(|err| MailError::TemplateInvalid {
            name: name.to_owned(),
            detail: format!("refused committed company template override: {err}"),
        })?;

        match blob {
            Some(bytes) => {
                let text = String::from_utf8(bytes).map_err(|_| MailError::TemplateInvalid {
                    name: name.to_owned(),
                    detail: "committed company template override is not valid UTF-8".into(),
                })?;
                Some((
                    text,
                    TemplateSource::CompanyOverride {
                        commit,
                        path: relative_path,
                    },
                ))
            }
            None => None,
        }
    } else {
        None
    };

    let (raw_yaml, source) = match loaded {
        Some(found) => found,
        None => match shipped_default(name) {
            Some(default_yaml) => (
                default_yaml.to_owned(),
                TemplateSource::ShippedDefault {
                    name: name.to_owned(),
                },
            ),
            None => {
                return Err(MailError::TemplateNotFound {
                    name: name.to_owned(),
                });
            }
        },
    };

    let doc = parse_template_yaml(name, &raw_yaml)?;

    let subject = match subject_override {
        Some(override_subject) => override_subject.trim().to_owned(),
        None => {
            let rendered = render_part(name, "subject", &doc.subject, variables, false)?;
            validate_subject(&rendered)?;
            rendered.trim().to_owned()
        }
    };

    let text = render_part(name, "text", &doc.text, variables, false)?;
    if text.trim().is_empty() {
        return Err(MailError::TemplateRender {
            name: name.to_owned(),
            detail: "rendered text body is blank".into(),
        });
    }

    let html = match doc.html.as_deref() {
        Some(html_src) => {
            let rendered = render_part(name, "html", html_src, variables, true)?;
            if rendered.trim().is_empty() {
                return Err(MailError::TemplateRender {
                    name: name.to_owned(),
                    detail: "rendered HTML body is blank".into(),
                });
            }
            Some(rendered)
        }
        None => None,
    };

    Ok(RenderedEmail {
        subject,
        text,
        html,
        source: Some(source),
    })
}
