//! Global capability-free LLM endpoint configuration (`llm` in
//! `~/.instrukt/instrukt.yaml`)
//! (`project/instrukt/spec/feature/configuration/layered-configuration`,
//! `project/instrukt/spec/domain/screening`).

use std::fmt;
use std::time::Duration;

use serde_json::json;
use serde_yaml_ng::Value;

use super::_effective::effective_value;
use super::_error::{ConfigError, Finding, FindingKind};
use super::_interpolate::{join, key_text};
use super::_layer::{Layer, inspected, read, read_project_usable, read_usable};
use super::_schema::{KeyFinding, LayerKind, non_blank_pattern, secret_reference};
use super::_secrets::{SecretSnapshot, SecretSource, SecretValue, reference};
use super::_validate::effective_todos_on;
use crate::home::Home;

/// The top-level global-layer key holding purpose-scoped LLM endpoint settings.
pub const LLM_KEY: &str = "llm";

/// The purpose key under `llm` for capability-free calls and `instrukt is-safe`.
pub const LLM_SCREENING_KEY: &str = "screening";

/// The purpose key under `llm` for company voice-message speech-to-text.
pub const LLM_TRANSCRIPTION_KEY: &str = "transcription";

/// Default per-request HTTP timeout (seconds) when `llm.screening.timeout` is omitted.
pub const DEFAULT_LLM_TIMEOUT_SECS: u64 = 45;

/// Default per-request HTTP timeout (seconds) when `llm.transcription.timeout` is omitted.
pub const DEFAULT_TRANSCRIPTION_TIMEOUT_SECS: u64 = 120;

/// Minimum allowed `llm.<purpose>.timeout` (seconds).
pub const MIN_LLM_TIMEOUT_SECS: u64 = 1;

/// Maximum allowed `llm.<purpose>.timeout` (seconds).
pub const MAX_LLM_TIMEOUT_SECS: u64 = 600;

const KNOWN_PURPOSES: [&str; 2] = [LLM_SCREENING_KEY, LLM_TRANSCRIPTION_KEY];
const REQUIRED_FIELDS: [&str; 2] = ["url", "model"];
const OPTIONAL_FIELDS: [&str; 2] = ["api_key", "timeout"];
const REDACTED_SECRET_PLACEHOLDER: &str = "<protected-file reference>";

/// Validated, admitted OpenAI-compatible endpoint configuration with optional
/// resolved API key held solely for HTTP I/O. Never implements `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct LlmEndpointConfig {
    pub url: url::Url,
    pub model: String,
    pub api_key: Option<SecretValue>,
    pub timeout: Duration,
}

impl fmt::Debug for LlmEndpointConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LlmEndpointConfig")
            .field("url", &self.url.as_str())
            .field("model", &self.model)
            .field("api_key", &self.api_key)
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Three-state admission result for a machine's global `llm.<purpose>`
/// declaration.
#[derive(Debug, Clone)]
pub enum LlmAdmission {
    /// Global layer has no `llm.<purpose>` declaration (or global layer does not exist).
    Unconfigured,
    /// Global `llm.<purpose>` declaration validated and resolved its optional API key.
    Admitted(Box<LlmEndpointConfig>),
    /// Global `llm` / `llm.<purpose>` declaration is present but invalid or missing its secret.
    Withheld(Vec<Finding>),
}

/// Whether `finding` belongs to `llm` or any `llm.*` purpose so it withholds
/// only its own LLM capability while leaving the rest of the global layer admitted.
pub fn withholds_llm(finding: &Finding) -> bool {
    finding.key == LLM_KEY || finding.key.starts_with("llm.")
}

fn withholds_llm_purpose(finding: &Finding, purpose_key: &str) -> bool {
    let prefix = join(LLM_KEY, purpose_key);
    finding.key == LLM_KEY
        || finding.key == prefix
        || finding
            .key
            .strip_prefix(&prefix)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// Whether `finding` withholds `llm.screening` admission (and therefore `modules.todos`).
pub fn withholds_llm_screening(finding: &Finding) -> bool {
    withholds_llm_purpose(finding, LLM_SCREENING_KEY)
}

/// Whether `finding` withholds `llm.transcription` admission.
pub fn withholds_llm_transcription(finding: &Finding) -> bool {
    withholds_llm_purpose(finding, LLM_TRANSCRIPTION_KEY)
}

/// Inspects the global layer's `llm.screening` declaration directly without
/// loading `agents.yaml` or project layers.
pub fn inspect_global_screening(home: &Home) -> Result<LlmAdmission, ConfigError> {
    inspect_global_purpose(home, LLM_SCREENING_KEY, DEFAULT_LLM_TIMEOUT_SECS)
}

/// Inspects the global layer's `llm.transcription` declaration directly without
/// loading `agents.yaml` or project layers.
pub fn inspect_global_transcription(home: &Home) -> Result<LlmAdmission, ConfigError> {
    inspect_global_purpose(
        home,
        LLM_TRANSCRIPTION_KEY,
        DEFAULT_TRANSCRIPTION_TIMEOUT_SECS,
    )
}

fn inspect_global_purpose(
    home: &Home,
    purpose_key: &str,
    default_timeout_secs: u64,
) -> Result<LlmAdmission, ConfigError> {
    let path = home.global_config();
    let Some(doc) = read(&path)? else {
        return Ok(LlmAdmission::Unconfigured);
    };
    let global = inspected(&Layer::Global, &path, doc.value)?;
    admit_purpose_from_layer(home, &path, &global, purpose_key, default_timeout_secs)
}

/// Resolves one `llm.<purpose>` admission from an already-read global layer
/// document using `<selected INSTRUKT_HOME>/secrets.env`.
pub(super) fn admit_purpose_from_layer(
    home: &Home,
    document: &std::path::Path,
    global: &Value,
    purpose_key: &str,
    default_timeout_secs: u64,
) -> Result<LlmAdmission, ConfigError> {
    let Some(raw) = global.get(LLM_KEY).filter(|value| !value.is_null()) else {
        return Ok(LlmAdmission::Unconfigured);
    };
    let mut key_findings = Vec::new();
    check_purpose(raw, LLM_KEY, purpose_key, &mut key_findings);
    let purpose_raw = raw
        .as_mapping()
        .and_then(|map| map.get(purpose_key))
        .filter(|value| !value.is_null());
    if key_findings.is_empty() && purpose_raw.is_none() {
        return Ok(LlmAdmission::Unconfigured);
    }
    let secrets = needs_purpose_secret(raw, purpose_key)
        .then(|| SecretSnapshot::read(home, &SecretSource::Machine));
    if let Some(secrets) = &secrets {
        check_purpose_secrets(raw, purpose_key, secrets, &mut key_findings);
    }
    if !key_findings.is_empty() {
        let findings = key_findings
            .into_iter()
            .map(|finding| Finding {
                document: document.to_path_buf(),
                key: finding.key,
                kind: finding.kind,
                message: finding.message,
            })
            .collect();
        return Ok(LlmAdmission::Withheld(findings));
    }
    let Some(endpoint_raw) = purpose_raw else {
        return Ok(LlmAdmission::Unconfigured);
    };
    let config = parse_endpoint_for(
        endpoint_raw,
        purpose_key,
        default_timeout_secs,
        secrets.as_ref(),
    )?;
    Ok(LlmAdmission::Admitted(Box::new(config)))
}

/// Resolves `llm.screening` from an effective configuration's value using
/// `<selected INSTRUKT_HOME>/secrets.env`.
pub(super) fn from_effective(
    home: &Home,
    value: &Value,
) -> Result<Option<LlmEndpointConfig>, ConfigError> {
    from_effective_purpose(home, value, LLM_SCREENING_KEY, DEFAULT_LLM_TIMEOUT_SECS)
}

/// Resolves `llm.transcription` from an effective configuration's value using
/// `<selected INSTRUKT_HOME>/secrets.env`.
pub(super) fn from_effective_transcription(
    home: &Home,
    value: &Value,
) -> Result<Option<LlmEndpointConfig>, ConfigError> {
    from_effective_purpose(
        home,
        value,
        LLM_TRANSCRIPTION_KEY,
        DEFAULT_TRANSCRIPTION_TIMEOUT_SECS,
    )
}

fn from_effective_purpose(
    home: &Home,
    value: &Value,
    purpose_key: &str,
    default_timeout_secs: u64,
) -> Result<Option<LlmEndpointConfig>, ConfigError> {
    let Some(raw) = value.get(LLM_KEY).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let mut findings = Vec::new();
    check_purpose(raw, LLM_KEY, purpose_key, &mut findings);
    let purpose_raw = raw
        .as_mapping()
        .and_then(|map| map.get(purpose_key))
        .filter(|v| !v.is_null());
    if findings.is_empty() && purpose_raw.is_none() {
        return Ok(None);
    }
    let secrets = needs_purpose_secret(raw, purpose_key)
        .then(|| SecretSnapshot::read(home, &SecretSource::Machine));
    if let Some(secrets) = &secrets {
        check_purpose_secrets(raw, purpose_key, secrets, &mut findings);
    }
    if let Some(first) = findings.into_iter().next() {
        return Err(ConfigError::InvalidValue {
            key: first.key,
            message: first.message,
        });
    }
    let Some(endpoint_raw) = purpose_raw else {
        return Ok(None);
    };
    parse_endpoint_for(
        endpoint_raw,
        purpose_key,
        default_timeout_secs,
        secrets.as_ref(),
    )
    .map(Some)
}

/// Redacts non-reference literal `api_key` values and embedded URL credentials,
/// queries, or fragments under `llm.*` before display or interpolation.
pub(super) fn redact(value: &mut Value) {
    let Some(llm) = value.get_mut(LLM_KEY).and_then(Value::as_mapping_mut) else {
        return;
    };
    for entry in llm.values_mut() {
        let Some(map) = entry.as_mapping_mut() else {
            continue;
        };
        if let Some(api_key) = map.get_mut("api_key")
            && !api_key.is_null()
            && !api_key.as_str().is_some_and(super::is_secret_reference)
        {
            *api_key = Value::String(REDACTED_SECRET_PLACEHOLDER.into());
        }
        if let Some(url_val) = map.get_mut("url")
            && let Some(raw) = url_val.as_str()
            && let Some(redacted) = redact_endpoint_url(raw)
        {
            *url_val = Value::String(redacted);
        }
    }
}

fn redact_endpoint_url(raw: &str) -> Option<String> {
    match url::Url::parse(raw.trim()) {
        Ok(mut parsed) => {
            let has_sensitive = !parsed.username().is_empty()
                || parsed.password().is_some()
                || parsed.query().is_some()
                || parsed.fragment().is_some();
            if !has_sensitive {
                return None;
            }
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.set_query(None);
            parsed.set_fragment(None);
            Some(parsed.to_string())
        }
        Err(_) => {
            if raw.contains('@') || raw.contains('?') || raw.contains('#') {
                Some(REDACTED_SECRET_PLACEHOLDER.into())
            } else {
                None
            }
        }
    }
}

/// Validates the shape of `llm` at `path` (syntax-only for `${NAME}` secret
/// references; secret-file resolution happens at call entry).
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    for (key, entry_value) in map {
        let purpose = key_text(key);
        let child = join(path, &purpose);
        if !KNOWN_PURPOSES.contains(&purpose.as_str()) {
            out.push(KeyFinding::new(
                &child,
                FindingKind::UnknownKey,
                "unknown key",
            ));
            continue;
        }
        if !entry_value.is_null() {
            check_endpoint(entry_value, &child, out);
        }
    }
}

fn check_purpose(value: &Value, path: &str, purpose_key: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    if let Some(entry_value) = map.get(purpose_key).filter(|v| !v.is_null()) {
        check_endpoint(entry_value, &join(path, purpose_key), out);
    }
}

fn check_endpoint(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    for required in REQUIRED_FIELDS {
        if !map.get(required).is_some_and(|v| !v.is_null()) {
            out.push(KeyFinding::new(
                &join(path, required),
                FindingKind::Missing,
                "missing",
            ));
        }
    }
    for (key, field_value) in map {
        let name = key_text(key);
        let child = join(path, &name);
        if !REQUIRED_FIELDS.contains(&name.as_str()) && !OPTIONAL_FIELDS.contains(&name.as_str()) {
            out.push(KeyFinding::new(
                &child,
                FindingKind::UnknownKey,
                "unknown key",
            ));
            continue;
        }
        if field_value.is_null() {
            continue;
        }
        match name.as_str() {
            "url" => {
                if !field_value
                    .as_str()
                    .is_some_and(super::_webhooks::ingress_url_admitted)
                {
                    out.push(KeyFinding::new(
                        &child,
                        FindingKind::InvalidValue,
                        "expected an absolute https URL (or loopback http URL) without embedded credentials, query or fragment",
                    ));
                }
            }
            "model" => {
                if !field_value.as_str().is_some_and(|s| !s.trim().is_empty()) {
                    out.push(KeyFinding::new(
                        &child,
                        FindingKind::InvalidValue,
                        "expected a non-empty model identifier",
                    ));
                }
            }
            "api_key" => {
                if !field_value.as_str().is_some_and(|s| reference(s).is_some()) {
                    out.push(KeyFinding::new(
                        &child,
                        FindingKind::InvalidValue,
                        "credentials must be an exact `${NAME}` secret reference into `~/.instrukt/secrets.env`; store the value with `instrukt secrets set <NAME>`",
                    ));
                }
            }
            "timeout"
                if field_value.as_u64().is_none_or(|seconds| {
                    !(MIN_LLM_TIMEOUT_SECS..=MAX_LLM_TIMEOUT_SECS).contains(&seconds)
                }) =>
            {
                out.push(KeyFinding::new(
                    &child,
                    FindingKind::InvalidValue,
                    format!(
                        "expected an integer timeout from {MIN_LLM_TIMEOUT_SECS} to {MAX_LLM_TIMEOUT_SECS} seconds"
                    ),
                ));
            }
            _ => {}
        }
    }
}

fn needs_purpose_secret(raw: &Value, purpose_key: &str) -> bool {
    raw.as_mapping()
        .and_then(|map| map.get(purpose_key))
        .and_then(Value::as_mapping)
        .and_then(|ep| ep.get("api_key"))
        .and_then(Value::as_str)
        .is_some_and(|s| reference(s).is_some())
}

pub(super) fn needs_secret_snapshot(raw: &Value) -> bool {
    KNOWN_PURPOSES
        .iter()
        .any(|purpose| needs_purpose_secret(raw, purpose))
}

/// Checks whether `global` provides a valid `llm.screening` configuration
/// (including optional `${NAME}` secret resolution against `home`). Returns
/// `None` when ready, or a `TodosNeedScreening` finding at `modules.todos`
/// naming the repair doors without disclosing secret values.
pub(super) fn todos_screening_finding(home: &Home, global: Option<&Value>) -> Option<KeyFinding> {
    let Some(raw) = global
        .and_then(|doc| doc.get(LLM_KEY))
        .filter(|v| !v.is_null())
    else {
        return Some(KeyFinding::new(
            "modules.todos",
            FindingKind::TodosNeedScreening,
            "todos require global `llm.screening` configuration; configure it with `instrukt config patch --global` (and store any referenced API key with `instrukt secrets set <NAME>`)",
        ));
    };
    let mut findings = Vec::new();
    check_purpose(raw, LLM_KEY, LLM_SCREENING_KEY, &mut findings);
    let screening_raw = raw
        .as_mapping()
        .and_then(|map| map.get(LLM_SCREENING_KEY))
        .filter(|v| !v.is_null());
    if findings.is_empty() && screening_raw.is_none() {
        return Some(KeyFinding::new(
            "modules.todos",
            FindingKind::TodosNeedScreening,
            "todos require global `llm.screening` configuration; configure it with `instrukt config patch --global` (and store any referenced API key with `instrukt secrets set <NAME>`)",
        ));
    }
    if needs_purpose_secret(raw, LLM_SCREENING_KEY) {
        let secrets = SecretSnapshot::read(home, &SecretSource::Machine);
        check_purpose_secrets(raw, LLM_SCREENING_KEY, &secrets, &mut findings);
    }
    if !findings.is_empty() {
        let detail = findings
            .iter()
            .map(|f| format!("{}: {}", f.key, f.message))
            .collect::<Vec<_>>()
            .join("; ");
        return Some(KeyFinding::new(
            "modules.todos",
            FindingKind::TodosNeedScreening,
            format!(
                "todos require a valid global `llm.screening` configuration ({detail}); fix it with `instrukt config patch --global` or `instrukt secrets set <NAME>`"
            ),
        ));
    }
    None
}

/// Whether `finding` withholds todos admission while leaving the rest of the
/// global layer admitted.
pub fn withholds_todos(finding: &Finding) -> bool {
    finding.kind == FindingKind::TodosNeedScreening
}

/// Checks whether `modules.todos` has its required valid global `llm.screening`
/// configuration for `(home, repo_root)`. Returns `None` when todos are off or
/// `llm.screening` is ready; otherwise returns the `TodosNeedScreening` finding.
pub fn validate_todos_screening(
    home: &Home,
    repo_root: Option<&std::path::Path>,
) -> Result<Option<Finding>, ConfigError> {
    let global = match super::_admitted::served(home) {
        Some(admitted) => admitted.global_layer().cloned(),
        None => read_usable(home, &Layer::Global)?,
    };
    let project = match repo_root {
        Some(root) => read_project_usable(home, root, global.as_ref())?,
        None => None,
    };
    let effective = effective_value(global.as_ref(), project.as_ref())?;
    if !effective_todos_on(&effective) {
        return Ok(None);
    }
    let Some(finding) = todos_screening_finding(home, global.as_ref()) else {
        return Ok(None);
    };
    let document = repo_root
        .map(|root| root.join(super::CONFIG_FILE_NAME))
        .unwrap_or_else(|| home.global_config());
    Ok(Some(Finding {
        document,
        key: finding.key,
        kind: finding.kind,
        message: finding.message,
    }))
}

/// Whether global document `global` already triggers `TodosNeedScreening`
/// (via any published project whose effective `modules.todos` is `true`).
pub(super) fn global_todos_need_screening(
    home: &Home,
    global: &Value,
) -> Result<bool, ConfigError> {
    let mut todos_active = false;
    for project_value in published_project_layers(home, global)? {
        let selected = effective_value(Some(global), project_value.as_ref())?;
        if effective_todos_on(&selected) {
            todos_active = true;
            break;
        }
    }
    Ok(todos_active && todos_screening_finding(home, Some(global)).is_some())
}

pub(super) fn published_project_layers(
    home: &Home,
    global: &Value,
) -> Result<Vec<Option<Value>>, ConfigError> {
    let records = crate::publication::PublishedRecord::load_all(home).map_err(|error| {
        ConfigError::InvalidValue {
            key: "modules.todos".into(),
            message: error.to_string(),
        }
    })?;
    let mut layers = Vec::new();
    for record in records.into_iter().filter(|p| p.checkout.is_dir()) {
        if let Ok(layer) = read_project_usable(home, &record.checkout, Some(global)) {
            layers.push(layer);
        }
    }
    Ok(layers)
}

fn check_purpose_secrets(
    value: &Value,
    purpose_key: &str,
    secrets: &SecretSnapshot,
    out: &mut Vec<KeyFinding>,
) {
    let Some(ref_text) = value
        .as_mapping()
        .and_then(|map| map.get(purpose_key))
        .and_then(Value::as_mapping)
        .and_then(|ep| ep.get("api_key"))
        .and_then(Value::as_str)
    else {
        return;
    };
    let Some(var_name) = reference(ref_text) else {
        return;
    };
    if let Err(error) = secrets.resolve(ref_text) {
        out.push(KeyFinding::new(
            &join(&join(LLM_KEY, purpose_key), "api_key"),
            FindingKind::Missing,
            format!("{error}; store it with `instrukt secrets set {var_name}`"),
        ));
    }
}

/// Checks at call entry that any optional `llm.<purpose>.api_key` `${NAME}`
/// reference resolves to a non-blank value in `<selected INSTRUKT_HOME>/secrets.env`.
pub(super) fn check_secrets(value: &Value, secrets: &SecretSnapshot, out: &mut Vec<KeyFinding>) {
    for purpose in KNOWN_PURPOSES {
        check_purpose_secrets(value, purpose, secrets, out);
    }
}

/// JSON Schema describing `llm`, `llm.screening`, and `llm.transcription` in
/// the global layer.
pub(super) fn json_schema() -> serde_json::Value {
    let non_blank = non_blank_pattern();
    json!({
        "type": "object",
        "description": "Direct capability-free LLM endpoints keyed by internal purpose (global layer only).",
        "additionalProperties": false,
        "properties": {
            "screening": {
                "type": "object",
                "description": "OpenAI-compatible chat-completions endpoint used by capability-free calls and `instrukt is-safe`.",
                "required": REQUIRED_FIELDS,
                "additionalProperties": false,
                "properties": {
                    "url": {
                        "type": "string",
                        "format": "uri",
                        "description": "Base URL of an OpenAI-compatible chat-completions service (`https://...`, or loopback `http://...`) with no embedded credentials, query, or fragment."
                    },
                    "model": {
                        "type": "string",
                        "pattern": non_blank,
                        "description": "Non-empty model identifier served by the endpoint. Bring a plain model with no built-in search or browsing; instrukt performs no runtime check on which model is configured."
                    },
                    "api_key": secret_reference(
                        "Optional API key for the screening endpoint (omit for local servers that need no key)",
                        LayerKind::Global,
                    ),
                    "timeout": {
                        "type": "integer",
                        "minimum": MIN_LLM_TIMEOUT_SECS,
                        "maximum": MAX_LLM_TIMEOUT_SECS,
                        "default": DEFAULT_LLM_TIMEOUT_SECS,
                        "description": "Per-request HTTP timeout in whole seconds."
                    }
                }
            },
            "transcription": {
                "type": "object",
                "description": "OpenAI-compatible audio transcription endpoint (`POST {url}/audio/transcriptions`) used for company voice messages. Voice audio leaves the computer when a cloud endpoint is configured; a local server keeps audio on the computer.",
                "required": REQUIRED_FIELDS,
                "additionalProperties": false,
                "properties": {
                    "url": {
                        "type": "string",
                        "format": "uri",
                        "description": "Base URL of an OpenAI-compatible audio transcription service (`https://...`, or loopback `http://...`) with no embedded credentials, query, or fragment. Inside an isolated company guest, loopback is the guest's own, so a host-box speech server is reachable only over `https://`."
                    },
                    "model": {
                        "type": "string",
                        "pattern": non_blank,
                        "description": "Non-empty speech-to-text model identifier served by the endpoint."
                    },
                    "api_key": secret_reference(
                        "Optional API key for the transcription endpoint (omit for local servers that need no key)",
                        LayerKind::Global,
                    ),
                    "timeout": {
                        "type": "integer",
                        "minimum": MIN_LLM_TIMEOUT_SECS,
                        "maximum": MAX_LLM_TIMEOUT_SECS,
                        "default": DEFAULT_TRANSCRIPTION_TIMEOUT_SECS,
                        "description": "Per-request HTTP timeout in whole seconds."
                    }
                }
            }
        }
    })
}

fn parse_endpoint_for(
    raw: &Value,
    purpose_key: &str,
    default_timeout_secs: u64,
    secrets: Option<&SecretSnapshot>,
) -> Result<LlmEndpointConfig, ConfigError> {
    let base = join(LLM_KEY, purpose_key);
    let map = raw.as_mapping().ok_or_else(|| ConfigError::InvalidValue {
        key: base.clone(),
        message: "expected a mapping".into(),
    })?;
    let str_field = |name: &str| -> Result<&str, ConfigError> {
        map.get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| ConfigError::InvalidValue {
                key: join(&base, name),
                message: "missing or invalid string".into(),
            })
    };
    let url_raw = str_field("url")?.trim();
    let url = url::Url::parse(url_raw).map_err(|err| ConfigError::InvalidValue {
        key: join(&base, "url"),
        message: err.to_string(),
    })?;
    let model = str_field("model")?.trim().to_owned();
    let api_key = match map.get("api_key").filter(|v| !v.is_null()) {
        Some(v) => {
            let ref_text = v.as_str().ok_or_else(|| ConfigError::InvalidValue {
                key: join(&base, "api_key"),
                message: "expected exact ${NAME} secret reference".into(),
            })?;
            let secrets = secrets.ok_or_else(|| ConfigError::InvalidValue {
                key: join(&base, "api_key"),
                message: "missing secrets snapshot".into(),
            })?;
            Some(SecretValue::new(secrets.resolve(ref_text)?))
        }
        None => None,
    };
    let timeout_secs = match map.get("timeout").filter(|v| !v.is_null()) {
        Some(v) => v
            .as_u64()
            .filter(|seconds| (MIN_LLM_TIMEOUT_SECS..=MAX_LLM_TIMEOUT_SECS).contains(seconds))
            .ok_or_else(|| ConfigError::InvalidValue {
                key: join(&base, "timeout"),
                message: format!(
                    "expected an integer timeout from {MIN_LLM_TIMEOUT_SECS} to {MAX_LLM_TIMEOUT_SECS} seconds"
                ),
            })?,
        None => default_timeout_secs,
    };
    Ok(LlmEndpointConfig {
        url,
        model,
        api_key,
        timeout: Duration::from_secs(timeout_secs),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LayerKind;

    #[test]
    fn check_accepts_https_url() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  url: 'https://api.example.com/v1'\n  model: plain-model\n  api_key: null\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn check_accepts_loopback_http_url() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  url: 'http://127.0.0.1:1234/v1'\n  model: plain-model\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn check_rejects_non_loopback_http_url() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  url: 'http://remote.example.com/v1'\n  model: plain-model\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.url"));
    }

    #[test]
    fn check_rejects_url_with_embedded_credentials_without_disclosing_password() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  url: 'https://user:pass-leak@api.example.com/v1'\n  model: plain-model\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.url"));
        assert!(findings.iter().all(|f| !f.message.contains("pass-leak")));
    }

    #[test]
    fn check_accepts_timeout_within_bounds() {
        let doc: Value = serde_yaml_ng::from_str(&format!(
            "screening:\n  url: http://127.0.0.1:1234/v1\n  model: plain\n  timeout: {DEFAULT_LLM_TIMEOUT_SECS}\n"
        ))
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn check_rejects_out_of_range_timeout() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  url: http://127.0.0.1:1234/v1\n  model: plain\n  timeout: 0\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.timeout"));
    }

    #[test]
    fn check_rejects_non_integer_timeout() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  url: http://127.0.0.1:1234/v1\n  model: plain\n  timeout: '45'\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.timeout"));
    }

    #[test]
    fn check_rejects_blank_model() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  url: http://127.0.0.1:1234/v1\n  model: '   '\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.model"));
    }

    #[test]
    fn check_rejects_literal_api_key_without_disclosing_value() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  url: http://127.0.0.1:1234/v1\n  model: plain\n  api_key: sk-literal-secret\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.api_key"));
        assert!(
            findings
                .iter()
                .all(|f| !f.message.contains("sk-literal-secret"))
        );
    }

    #[test]
    fn check_rejects_unknown_purpose() {
        let doc: Value =
            serde_yaml_ng::from_str("other_purpose:\n  url: https://example.com\n").unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(
            findings
                .iter()
                .any(|f| f.key == "llm.other_purpose" && f.kind == FindingKind::UnknownKey)
        );
    }

    #[test]
    fn check_rejects_unknown_screening_subkey() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  url: http://127.0.0.1:1234/v1\n  model: plain\n  extra: 1\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(
            findings
                .iter()
                .any(|f| f.key == "llm.screening.extra" && f.kind == FindingKind::UnknownKey)
        );
    }

    #[test]
    fn llm_is_refused_in_project_layer() {
        let project_doc: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nllm:\n  screening:\n    url: http://127.0.0.1:1234/v1\n    model: m\n",
            crate::config::PROJECT_SCHEMA_VERSION
        ))
        .unwrap();
        let project_findings = crate::config::_schema::check(&project_doc, LayerKind::Project);
        assert!(
            project_findings
                .iter()
                .any(|f| f.key == "llm" && f.kind == FindingKind::NotPermittedInLayer)
        );
    }

    #[test]
    fn llm_is_refused_in_company_layer() {
        let company_doc: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\ncompany: acme\nllm:\n  screening:\n    url: http://127.0.0.1:1234/v1\n    model: m\n",
            crate::config::COMPANY_SCHEMA_VERSION
        ))
        .unwrap();
        let company_findings = crate::config::_schema::check(&company_doc, LayerKind::Company);
        assert!(
            company_findings
                .iter()
                .any(|f| f.key == "llm" && f.kind == FindingKind::NotPermittedInLayer)
        );
    }

    #[test]
    fn redact_replaces_literal_api_key() {
        let mut doc: Value = serde_yaml_ng::from_str(
            "llm:\n  screening:\n    url: http://127.0.0.1:1234/v1\n    model: plain-model\n    api_key: literal-key-leaked\n",
        )
        .unwrap();
        redact(&mut doc);
        assert_eq!(
            doc["llm"]["screening"]["api_key"].as_str(),
            Some(REDACTED_SECRET_PLACEHOLDER)
        );
    }

    #[test]
    fn redact_strips_embedded_url_credentials() {
        let mut doc: Value = serde_yaml_ng::from_str(
            "llm:\n  screening:\n    url: https://user:url-secret@api.example.com:8443/v1?token=q-secret#frag\n    model: plain-model\n",
        )
        .unwrap();
        redact(&mut doc);
        assert_eq!(
            doc["llm"]["screening"]["url"].as_str(),
            Some("https://api.example.com:8443/v1")
        );
    }

    #[test]
    fn redact_preserves_secret_reference() {
        let mut doc: Value = serde_yaml_ng::from_str(
            "llm:\n  screening:\n    url: http://127.0.0.1:1234/v1\n    model: plain-model\n    api_key: ${SCREENING_KEY}\n",
        )
        .unwrap();
        redact(&mut doc);
        assert_eq!(
            doc["llm"]["screening"]["api_key"].as_str(),
            Some("${SCREENING_KEY}")
        );
    }

    #[test]
    fn check_accepts_transcription_https_and_loopback_http() {
        for url in ["https://stt.example.com/v1", "http://127.0.0.1:8000/v1"] {
            let doc: Value = serde_yaml_ng::from_str(&format!(
                "transcription:\n  url: '{url}'\n  model: whisper-large-v3\n  timeout: {DEFAULT_TRANSCRIPTION_TIMEOUT_SECS}\n"
            ))
            .unwrap();
            let mut findings = Vec::new();
            check(&doc, LLM_KEY, &mut findings);
            assert!(findings.is_empty(), "url={url} findings={findings:?}");
        }
    }

    #[test]
    fn check_rejects_transcription_non_loopback_http_and_out_of_range_timeout() {
        let doc: Value = serde_yaml_ng::from_str(
            "transcription:\n  url: 'http://192.168.1.10:8000/v1'\n  model: whisper\n  timeout: 601\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.transcription.url"));
        assert!(
            findings
                .iter()
                .any(|f| f.key == "llm.transcription.timeout")
        );
    }

    #[test]
    fn redact_covers_transcription_api_key_and_url_credentials() {
        let mut doc: Value = serde_yaml_ng::from_str(
            "llm:\n  transcription:\n    url: https://user:stt-pass@stt.example.com/v1?k=secret#frag\n    model: whisper\n    api_key: literal-stt-secret\n",
        )
        .unwrap();
        redact(&mut doc);
        assert_eq!(
            doc["llm"]["transcription"]["url"].as_str(),
            Some("https://stt.example.com/v1")
        );
        assert_eq!(
            doc["llm"]["transcription"]["api_key"].as_str(),
            Some(REDACTED_SECRET_PLACEHOLDER)
        );
    }

    #[test]
    fn inspect_global_transcription_defaults_timeout_and_resolves_secret() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir =
            std::env::temp_dir().join(format!("instrukt-llm-transcription-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = Home::at_user_home(dir.clone());
        std::fs::create_dir_all(home.root()).unwrap();
        let secrets = home.secrets_file();
        std::fs::write(&secrets, "STT_KEY=stt-token-42\n").unwrap();
        std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(
            home.global_config(),
            format!(
                "schema_version: {}\nllm:\n  transcription:\n    url: http://127.0.0.1:8000/v1\n    model: whisper-1\n    api_key: '${{STT_KEY}}'\n",
                crate::config::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let LlmAdmission::Admitted(cfg) = inspect_global_transcription(&home).unwrap() else {
            panic!("expected admitted transcription endpoint");
        };
        assert_eq!(cfg.model, "whisper-1");
        assert_eq!(
            cfg.timeout,
            Duration::from_secs(DEFAULT_TRANSCRIPTION_TIMEOUT_SECS)
        );
        assert_eq!(
            cfg.api_key.as_ref().map(|s| s.expose()),
            Some("stt-token-42")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn todos_screening_finding_ignores_invalid_transcription() {
        let dir = std::env::temp_dir().join(format!(
            "instrukt-llm-todos-isolation-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = Home::at_user_home(dir.clone());
        let global: Value = serde_yaml_ng::from_str(
            "llm:\n  screening:\n    url: http://127.0.0.1:1234/v1\n    model: plain\n  transcription:\n    url: http://remote.example.com/v1\n    model: whisper\n",
        )
        .unwrap();
        assert!(todos_screening_finding(&home, Some(&global)).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
