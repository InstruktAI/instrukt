//! Per-company jailed runtime configuration (`jailed_runtime` in `company.yaml`)
//! (`project/instrukt/spec/feature/runner/procedure-isolation`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_yaml_ng::Value;

use super::_error::{ConfigError, Finding, FindingKind};
use super::_interpolate::{join, key_text};
use super::_schema::{KeyFinding, NON_BLANK_PATTERN, company_secret_field};
use super::_secrets::{SecretSnapshot, reference};
use crate::ids::ProjectSlug;

/// Top-level `company.yaml` key for jailed procedure execution settings.
pub const JAILED_RUNTIME_KEY: &str = "jailed_runtime";

/// Whether `key` belongs to the `jailed_runtime` section.
pub(super) fn is_jailed_runtime_key(key: &str) -> bool {
    key == JAILED_RUNTIME_KEY
        || key.starts_with("jailed_runtime.")
        || key.starts_with("jailed_runtime[")
}

/// Whether `finding` withholds jailed-runtime admission without breaking
/// unrelated company capabilities.
pub fn withholds_jailed_runtime(finding: &Finding) -> bool {
    is_jailed_runtime_key(&finding.key)
}

/// Default Docker image built for running Pi inside ephemeral per-turn jail containers.
pub const DEFAULT_JAILED_IMAGE: &str = "instrukt-jailed-pi:1.10.0-2";

/// Admitted API-key provider families supported by Pi's built-in catalog and
/// the guest Provider Gateway.
pub const SUPPORTED_JAILED_PROVIDERS: [&str; 8] = [
    "google",
    "anthropic",
    "openai",
    "openrouter",
    "groq",
    "deepseek",
    "xai",
    "mistral",
];

/// Standard customer-selector CLI flag names rejected by default unless
/// overridden, preventing jailed arguments from selecting another customer.
pub const DEFAULT_REJECTED_CUSTOMER_FLAGS: [&str; 10] = [
    "--customer",
    "--customer-id",
    "--customer-email",
    "--email",
    "--user",
    "--user-id",
    "--account",
    "--account-id",
    "--speaker",
    "--on-behalf-of",
];

/// One ordered API-key provider/model candidate for a company's jailed turns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JailedProviderCandidate {
    pub provider: String,
    pub model: String,
    /// Exact `${NAME}` reference resolved from `companies/<company>/secrets.env`.
    pub api_key: String,
    /// Optional explicit HTTP/HTTPS base URL override (never containing userinfo).
    pub base_url: Option<String>,
}

/// One trusted guest CLI executable declared by a company for `jail.tools` `- cli: <name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JailedCliTool {
    pub name: ProjectSlug,
    pub executable: PathBuf,
    /// Optional guest-injected environment variable carrying the verified customer identity.
    pub customer_env: Option<String>,
    /// Flag names rejected if supplied by the jailed agent (merged with standard selector flags).
    pub reject_customer_flags: Vec<String>,
    /// Optional allowlist of permitted leading flags (`--flag`); empty permits any non-rejected arg.
    pub allowed_flags: Vec<String>,
}

/// Company-level jailed runtime configuration parsed from `company.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JailedRuntimeConfig {
    pub candidates: Vec<JailedProviderCandidate>,
    pub cli_tools: BTreeMap<ProjectSlug, JailedCliTool>,
    pub image: String,
}

fn finding(key: &str, kind: FindingKind, message: impl Into<String>) -> KeyFinding {
    KeyFinding::new(key, kind, message)
}

fn valid_env_var_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == b'_')
        && bytes.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

fn check_base_url(raw: &str, at: &str, out: &mut Vec<KeyFinding>) {
    match url::Url::parse(raw) {
        Ok(parsed) => {
            if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
                out.push(finding(
                    at,
                    FindingKind::InvalidValue,
                    "expected an http:// or https:// URL with a host",
                ));
            } else if !parsed.username().is_empty() || parsed.password().is_some() {
                out.push(finding(
                    at,
                    FindingKind::InvalidValue,
                    "base_url must not contain embedded credentials; store API keys via `${NAME}`",
                ));
            }
        }
        Err(error) => {
            out.push(finding(
                at,
                FindingKind::InvalidValue,
                format!("invalid URL: {error}"),
            ));
        }
    }
}

/// Structural validation of `company.yaml`'s optional `jailed_runtime` block.
pub(super) fn check_jailed_runtime(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping with a non-empty `candidates` list",
        ));
        return;
    };
    for key in map.keys() {
        let key_str = key_text(key);
        if !matches!(key_str.as_str(), "candidates" | "cli_tools" | "image") {
            out.push(finding(
                &join(path, &key_str),
                FindingKind::UnknownKey,
                "unknown key in jailed_runtime",
            ));
        }
    }
    if let Some(image) = map.get("image") {
        let valid = image
            .as_str()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty() && !s.chars().any(char::is_whitespace));
        if !valid {
            out.push(finding(
                &join(path, "image"),
                FindingKind::InvalidValue,
                "expected a non-empty Docker image reference without whitespace",
            ));
        }
    }
    let candidates_path = join(path, "candidates");
    match map.get("candidates").and_then(Value::as_sequence) {
        Some(list) if !list.is_empty() => {
            for (index, item) in list.iter().enumerate() {
                let item_path = format!("{candidates_path}[{index}]");
                check_candidate(item, &item_path, out);
            }
        }
        _ => {
            out.push(finding(
                &candidates_path,
                FindingKind::InvalidValue,
                "expected a non-empty ordered list of API-key provider candidates",
            ));
        }
    }
    if let Some(cli_tools) = map.get("cli_tools") {
        check_cli_tools(cli_tools, &join(path, "cli_tools"), out);
    }
}

fn check_candidate(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping with `provider`, `model`, and `api_key`",
        ));
        return;
    };
    for key in map.keys() {
        let key_str = key_text(key);
        if !matches!(
            key_str.as_str(),
            "provider" | "model" | "api_key" | "base_url"
        ) {
            out.push(finding(
                &join(path, &key_str),
                FindingKind::UnknownKey,
                "unknown key in jailed_runtime candidate",
            ));
        }
    }
    match map.get("provider").and_then(Value::as_str) {
        Some(p) if SUPPORTED_JAILED_PROVIDERS.contains(&p) => {}
        _ => out.push(finding(
            &join(path, "provider"),
            FindingKind::InvalidValue,
            format!("expected one of: {}", SUPPORTED_JAILED_PROVIDERS.join(", ")),
        )),
    }
    match map.get("model").and_then(Value::as_str).map(str::trim) {
        Some(m) if !m.is_empty() => {}
        _ => out.push(finding(
            &join(path, "model"),
            FindingKind::InvalidValue,
            "expected a non-blank model identifier",
        )),
    }
    match map.get("api_key").and_then(Value::as_str) {
        Some(raw) if reference(raw).is_some() => {}
        _ => out.push(finding(
            &join(path, "api_key"),
            FindingKind::InvalidValue,
            "expected a `${NAME}` reference stored in the company's protected secrets.env, never a literal key",
        )),
    }
    if let Some(raw_url) = map.get("base_url") {
        match raw_url.as_str() {
            Some(s) => check_base_url(s, &join(path, "base_url"), out),
            None => out.push(finding(
                &join(path, "base_url"),
                FindingKind::InvalidValue,
                "expected an http:// or https:// URL string",
            )),
        }
    }
}

fn check_cli_tools(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of tool slugs to trusted executable definitions",
        ));
        return;
    };
    for (key, entry) in map {
        let name = key_text(key);
        let at = join(path, &name);
        if ProjectSlug::parse(&name).is_err() {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                "a cli_tools key follows the grammar of a project slug",
            ));
        } else if name == "helpdesk-hand-over" {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                "`helpdesk-hand-over` is reserved for the built-in deterministic guest hand-over action",
            ));
        }
        let Some(entry_map) = entry.as_mapping() else {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                "expected a mapping with `executable`",
            ));
            continue;
        };
        for field in entry_map.keys() {
            let field_str = key_text(field);
            if !matches!(
                field_str.as_str(),
                "executable" | "customer_env" | "reject_customer_flags" | "allowed_flags"
            ) {
                out.push(finding(
                    &join(&at, &field_str),
                    FindingKind::UnknownKey,
                    "unknown key in jailed_runtime.cli_tools entry",
                ));
            }
        }
        match entry_map.get("executable").and_then(Value::as_str) {
            Some(exec)
                if PathBuf::from(exec).is_absolute() && !exec.chars().any(char::is_control) => {}
            _ => out.push(finding(
                &join(&at, "executable"),
                FindingKind::InvalidValue,
                "expected an absolute executable path",
            )),
        }
        if let Some(env_val) = entry_map.get("customer_env")
            && !env_val.as_str().is_some_and(valid_env_var_name)
        {
            out.push(finding(
                &join(&at, "customer_env"),
                FindingKind::InvalidValue,
                "expected an uppercase environment variable name matching `[A-Z_][A-Z0-9_]*`",
            ));
        }
        for flag_list_key in ["reject_customer_flags", "allowed_flags"] {
            if let Some(list_val) = entry_map.get(flag_list_key) {
                let valid = list_val.as_sequence().is_some_and(|items| {
                    items.iter().all(|item| {
                        item.as_str().is_some_and(|s| {
                            s.starts_with('-')
                                && s.len() >= 2
                                && !s.chars().any(|c| c.is_whitespace() || c.is_control())
                        })
                    })
                });
                if !valid {
                    out.push(finding(
                        &join(&at, flag_list_key),
                        FindingKind::InvalidValue,
                        "expected a list of flag names starting with `-`",
                    ));
                }
            }
        }
    }
}

/// Checks that every `jailed_runtime.candidates[*].api_key` resolves in the
/// company's protected `secrets.env`.
pub(super) fn check_jailed_secrets(
    secrets: &SecretSnapshot,
    company: &ProjectSlug,
    value: &Value,
) -> Vec<KeyFinding> {
    let Some(candidates) = value
        .get(JAILED_RUNTIME_KEY)
        .and_then(|j| j.get("candidates"))
        .and_then(Value::as_sequence)
    else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (index, item) in candidates.iter().enumerate() {
        let Some(ref_text) = item.get("api_key").and_then(Value::as_str) else {
            continue;
        };
        if reference(ref_text).is_none() {
            continue;
        }
        if let Err(error) = secrets.resolve(ref_text) {
            found.push(finding(
                &format!("{JAILED_RUNTIME_KEY}.candidates[{index}].api_key"),
                FindingKind::UnresolvedReference,
                format!("company {company}: {error}"),
            ));
        }
    }
    found
}

/// Parses a validated `jailed_runtime` block from `company.yaml`.
pub(super) fn parse_jailed_runtime(
    raw: Option<&Value>,
) -> Result<Option<JailedRuntimeConfig>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let mut findings = Vec::new();
    check_jailed_runtime(raw, JAILED_RUNTIME_KEY, &mut findings);
    if let Some(first) = findings.first() {
        return Err(ConfigError::InvalidValue {
            key: first.key.clone(),
            message: first.message.clone(),
        });
    }
    let invalid = |k: &str, msg: &str| ConfigError::InvalidValue {
        key: k.to_owned(),
        message: msg.to_owned(),
    };
    let map = raw
        .as_mapping()
        .ok_or_else(|| invalid(JAILED_RUNTIME_KEY, "expected a mapping"))?;
    let image = map
        .get("image")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|| DEFAULT_JAILED_IMAGE.to_owned());
    let mut candidates = Vec::new();
    for item in map
        .get("candidates")
        .and_then(Value::as_sequence)
        .ok_or_else(|| invalid("jailed_runtime.candidates", "expected a list"))?
    {
        let m = item
            .as_mapping()
            .ok_or_else(|| invalid("jailed_runtime.candidates", "expected a mapping"))?;
        let provider = m
            .get("provider")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("jailed_runtime.candidates.provider", "missing provider"))?
            .to_owned();
        let model = m
            .get("model")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("jailed_runtime.candidates.model", "missing model"))?
            .trim()
            .to_owned();
        let api_key = m
            .get("api_key")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("jailed_runtime.candidates.api_key", "missing api_key"))?
            .to_owned();
        let base_url = m.get("base_url").and_then(Value::as_str).map(str::to_owned);
        candidates.push(JailedProviderCandidate {
            provider,
            model,
            api_key,
            base_url,
        });
    }
    let mut cli_tools = BTreeMap::new();
    if let Some(tools_map) = map.get("cli_tools").and_then(Value::as_mapping) {
        for (key, entry) in tools_map {
            let name = ProjectSlug::parse(&key_text(key))
                .map_err(|_| invalid("jailed_runtime.cli_tools", "invalid tool slug"))?;
            let m = entry
                .as_mapping()
                .ok_or_else(|| invalid("jailed_runtime.cli_tools", "expected a mapping"))?;
            let executable =
                PathBuf::from(m.get("executable").and_then(Value::as_str).ok_or_else(|| {
                    invalid("jailed_runtime.cli_tools.executable", "missing executable")
                })?);
            let customer_env = m
                .get("customer_env")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let reject_customer_flags = m
                .get("reject_customer_flags")
                .and_then(Value::as_sequence)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let allowed_flags = m
                .get("allowed_flags")
                .and_then(Value::as_sequence)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            cli_tools.insert(
                name.clone(),
                JailedCliTool {
                    name,
                    executable,
                    customer_env,
                    reject_customer_flags,
                    allowed_flags,
                },
            );
        }
    }
    Ok(Some(JailedRuntimeConfig {
        candidates,
        cli_tools,
        image,
    }))
}

/// Editor JSON Schema for `company.yaml`'s optional `jailed_runtime` block.
pub(super) fn jailed_runtime_schema() -> serde_json::Value {
    let mut secret_ref = schemars::json_schema!({
        "description": "API key stored in this company's protected secrets.env (`${NAME}` reference, never a literal value)."
    });
    company_secret_field(&mut secret_ref);
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["candidates"],
        "description": "Per-company isolated container runtime settings for stranger-facing jailed procedures (Pi over ordered API-key provider candidates; never subscription OAuth).",
        "properties": {
            "image": {
                "type": "string",
                "pattern": NON_BLANK_PATTERN,
                "default": DEFAULT_JAILED_IMAGE,
                "description": "Docker image containing the pinned Pi jailed entrypoint."
            },
            "candidates": {
                "type": "array",
                "minItems": 1,
                "description": "Ordered API-key provider and model candidates tried in sequence with automatic failover on credit exhaustion, rate limit, auth failure, or provider error.",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["provider", "model", "api_key"],
                    "properties": {
                        "provider": {
                            "type": "string",
                            "enum": SUPPORTED_JAILED_PROVIDERS,
                            "description": "Admitted API-key provider family. For `google`, use a Paid billing-enabled Google Cloud project key (no training/human review; required for EEA/UK/Switzerland users). For `openrouter`, `jailed-runtime` automatically enforces `provider.data_collection: deny`."
                        },
                        "model": {
                            "type": "string",
                            "pattern": NON_BLANK_PATTERN,
                            "description": "Model identifier accepted by the chosen provider."
                        },
                        "api_key": secret_ref.to_value(),
                        "base_url": {
                            "type": "string",
                            "description": "Optional explicit HTTP/HTTPS provider endpoint override without embedded credentials."
                        }
                    }
                }
            },
            "cli_tools": {
                "type": "object",
                "description": "Optional trusted guest CLI executables callable by company-authored jailed procedures declaring `- cli: <name>`.",
                "propertyNames": { "type": "string", "pattern": "^[a-z0-9][a-z0-9._-]*$" },
                "additionalProperties": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["executable"],
                    "properties": {
                        "executable": {
                            "type": "string",
                            "pattern": "^/",
                            "description": "Absolute path to the guest executable invoked directly without a shell."
                        },
                        "customer_env": {
                            "type": "string",
                            "pattern": "^[A-Z_][A-Z0-9_]*$",
                            "description": "Optional environment variable name carrying the verified customer identity injected by the guest proxy."
                        },
                        "reject_customer_flags": {
                            "type": "array",
                            "items": { "type": "string", "pattern": "^-[^\\s]+$" },
                            "description": "Additional CLI flag names refused when supplied by a jailed agent."
                        },
                        "allowed_flags": {
                            "type": "array",
                            "items": { "type": "string", "pattern": "^-[^\\s]+$" },
                            "description": "Optional allowlist of permitted CLI flags."
                        }
                    }
                }
            }
        }
    })
}

/// Redacts any literal (non-`${NAME}` reference) `api_key` values under
/// `jailed_runtime.candidates` before config inspection output.
pub(super) fn redact(value: &mut Value) {
    let Some(candidates) = value
        .get_mut(JAILED_RUNTIME_KEY)
        .and_then(|j| j.get_mut("candidates"))
        .and_then(Value::as_sequence_mut)
    else {
        return;
    };
    for candidate in candidates {
        if let Some(api_key) = candidate.get_mut("api_key")
            && !api_key.as_str().is_some_and(super::is_secret_reference)
        {
            *api_key = Value::String("[redacted]".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn valid_jailed_runtime_parses_candidates_and_cli_tools() {
        let doc = yaml(
            r#"
candidates:
  - provider: google
    model: gemini-2.5-flash
    api_key: ${JAILED_GOOGLE_KEY}
  - provider: openrouter
    model: google/gemini-2.5-flash
    api_key: ${JAILED_OPENROUTER_KEY}
cli_tools:
  shipment-status:
    executable: /usr/local/bin/shipment-status
    customer_env: INSTRUKT_VERIFIED_CUSTOMER
    reject_customer_flags: ["--cust"]
    allowed_flags: ["--order"]
"#,
        );
        let parsed = parse_jailed_runtime(Some(&doc)).unwrap().unwrap();
        assert_eq!(parsed.candidates.len(), 2);
        assert_eq!(parsed.candidates[0].provider, "google");
        assert_eq!(parsed.candidates[1].provider, "openrouter");
        assert_eq!(parsed.image, DEFAULT_JAILED_IMAGE);
        let slug = ProjectSlug::parse("shipment-status").unwrap();
        let cli = parsed.cli_tools.get(&slug).unwrap();
        assert_eq!(
            cli.executable,
            PathBuf::from("/usr/local/bin/shipment-status")
        );
        assert_eq!(
            cli.customer_env.as_deref(),
            Some("INSTRUKT_VERIFIED_CUSTOMER")
        );
    }

    #[test]
    fn literal_api_key_empty_candidates_and_relative_executable_are_refused() {
        for bad in [
            "candidates: []",
            "candidates:\n  - provider: google\n    model: m\n    api_key: sk-literal-key",
            "candidates:\n  - provider: unknown-provider\n    model: m\n    api_key: ${KEY}",
            "candidates:\n  - provider: google\n    model: m\n    api_key: ${KEY}\ncli_tools:\n  t:\n    executable: relative/bin",
        ] {
            let mut found = Vec::new();
            check_jailed_runtime(&yaml(bad), JAILED_RUNTIME_KEY, &mut found);
            assert!(!found.is_empty(), "expected findings for:\n{bad}");
        }
    }
}
