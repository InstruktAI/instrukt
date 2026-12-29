//! Global capability-free LLM endpoint configuration (`llm` in
//! `~/.instrukt/instrukt.yaml`)
//! (`project/instrukt/spec/feature/configuration/layered-configuration`,
//! `project/instrukt/spec/domain/screening`).

use std::fmt;
use std::time::Duration;

use serde_yaml_ng::Value;

use super::_effective::effective_value;
use super::_error::{ConfigError, Finding, FindingKind};
use super::_interpolate::{join, key_text};
use super::_layer::{Layer, read_project_usable, read_usable};
use super::_schema::{KeyFinding, NON_BLANK_PATTERN, global_secret_field, schema_for};
use super::_secrets::{SecretSnapshot, SecretSource, SecretValue, reference};
use super::_url::{INGRESS_ENDPOINT, is_admitted, redact_url};
use super::_validate::effective_todos_on;
use crate::home::Home;
use crate::ids::ProjectSlug;

/// The top-level global-layer key holding purpose-scoped LLM endpoint settings.
pub const LLM_KEY: &str = "llm";

/// The purpose key under `llm` for capability-free calls and `instrukt is-safe`.
pub const LLM_SCREENING_KEY: &str = "screening";

/// The purpose key under `llm` for company voice-message speech-to-text.
pub const LLM_TRANSCRIPTION_KEY: &str = "transcription";

/// Declared capability-free purposes whose canonical shape is a non-empty
/// ordered list of endpoint mappings (used by validation, admission, and
/// forward global schema migration).
pub(super) const CAPABILITY_FREE_PURPOSES: [&str; 1] = [LLM_SCREENING_KEY];

/// Default per-request HTTP timeout (seconds) when `llm.screening.<index>.timeout` is omitted.
pub const DEFAULT_LLM_TIMEOUT_SECS: u64 = 45;

/// Default per-request HTTP timeout (seconds) when `llm.transcription.timeout` is omitted.
pub const DEFAULT_TRANSCRIPTION_TIMEOUT_SECS: u64 = 120;

/// Minimum allowed `llm.<purpose>` timeout (seconds).
pub const MIN_LLM_TIMEOUT_SECS: u64 = 1;

/// Maximum allowed `llm.<purpose>` timeout (seconds).
pub const MAX_LLM_TIMEOUT_SECS: u64 = 600;

const KNOWN_PURPOSES: [&str; 2] = [LLM_SCREENING_KEY, LLM_TRANSCRIPTION_KEY];
const REQUIRED_FIELDS: [&str; 2] = ["url", "model"];
const OPTIONAL_FIELDS: [&str; 2] = ["api_key", "timeout"];
const REDACTED_SECRET_PLACEHOLDER: &str = "<protected-file reference>";
const EXPECTED_ENDPOINT_LIST: &str = "expected a non-empty list of endpoint mappings";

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

/// Privately constructed non-empty ordered sequence of admitted capability-free
/// endpoints. Preserves declared failover order without sorting, prefixing, or
/// deduplicating occurrences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmEndpoints {
    entries: Vec<LlmEndpointConfig>,
}

impl LlmEndpoints {
    fn from_non_empty(entries: Vec<LlmEndpointConfig>) -> Option<Self> {
        if entries.is_empty() {
            None
        } else {
            Some(Self { entries })
        }
    }

    pub fn as_slice(&self) -> &[LlmEndpointConfig] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, LlmEndpointConfig> {
        self.entries.iter()
    }
}

/// Three-state admission result for a machine's global `llm.<purpose>`
/// declaration. Defaults to a single [`LlmEndpointConfig`] (audio
/// transcription); capability-free purposes specialize `T = LlmEndpoints`.
#[derive(Debug, Clone)]
pub enum LlmAdmission<T = LlmEndpointConfig> {
    /// Global layer has no `llm.<purpose>` declaration (or global layer does not exist).
    Unconfigured,
    /// Global `llm.<purpose>` declaration validated and resolved every optional API key.
    Admitted(Box<T>),
    /// Global `llm` / `llm.<purpose>` declaration is present but invalid or missing a secret.
    Withheld(Vec<Finding>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PurposeCardinality {
    OrderedList,
    Single,
}

fn purpose_cardinality(purpose_key: &str) -> PurposeCardinality {
    if CAPABILITY_FREE_PURPOSES.contains(&purpose_key) {
        PurposeCardinality::OrderedList
    } else {
        PurposeCardinality::Single
    }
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
/// loading `agents.yaml` or project layers, checking the global schema under
/// `home.opening()` before purpose lookup or secret resolution.
pub fn inspect_global_screening(home: &Home) -> Result<LlmAdmission<LlmEndpoints>, ConfigError> {
    let path = home.global_config();
    let Some(global) = read_usable(home, &Layer::Global)? else {
        return Ok(LlmAdmission::Unconfigured);
    };
    admit_ordered_purpose_from_layer(
        home,
        &path,
        &global,
        LLM_SCREENING_KEY,
        DEFAULT_LLM_TIMEOUT_SECS,
    )
}

/// Inspects the global layer's `llm.transcription` declaration directly without
/// loading `agents.yaml` or project layers, checking the global schema under
/// `home.opening()` before purpose lookup or secret resolution.
pub fn inspect_global_transcription(home: &Home) -> Result<LlmAdmission, ConfigError> {
    let path = home.global_config();
    let Some(global) = read_usable(home, &Layer::Global)? else {
        return Ok(LlmAdmission::Unconfigured);
    };
    admit_purpose_from_layer(
        home,
        &path,
        &global,
        LLM_TRANSCRIPTION_KEY,
        DEFAULT_TRANSCRIPTION_TIMEOUT_SECS,
    )
}

/// Result of inspecting one `llm.<purpose>` declaration in a global or
/// effective document before projecting into caller-specific errors or types.
enum PurposeAssessment<'a> {
    Absent,
    Invalid(Vec<KeyFinding>),
    Valid {
        raw: &'a Value,
        secrets: Option<SecretSnapshot>,
    },
}

fn assess_purpose<'a>(
    home: &Home,
    doc: Option<&'a Value>,
    purpose_key: &str,
) -> PurposeAssessment<'a> {
    let Some(raw) = doc.and_then(|value| value.get(LLM_KEY)) else {
        return PurposeAssessment::Absent;
    };
    let mut findings = Vec::new();
    check_purpose(raw, LLM_KEY, purpose_key, &mut findings);
    let purpose_raw = match purpose_cardinality(purpose_key) {
        // Explicit `null` on an ordered-list purpose is a malformed stored
        // declaration (merge-patch deletion removes the key before validation).
        PurposeCardinality::OrderedList => raw.as_mapping().and_then(|map| map.get(purpose_key)),
        PurposeCardinality::Single => raw
            .as_mapping()
            .and_then(|map| map.get(purpose_key))
            .filter(|value| !value.is_null()),
    };
    if findings.is_empty() && purpose_raw.is_none() {
        return PurposeAssessment::Absent;
    }
    let secrets = needs_purpose_secret(raw, purpose_key)
        .then(|| SecretSnapshot::read(home, &SecretSource::Machine));
    if let Some(secrets) = &secrets {
        check_purpose_secrets(raw, purpose_key, secrets, &mut findings);
    }
    if !findings.is_empty() {
        return PurposeAssessment::Invalid(findings);
    }
    match purpose_raw {
        Some(raw) => PurposeAssessment::Valid { raw, secrets },
        None => PurposeAssessment::Absent,
    }
}

fn to_document_findings(document: &std::path::Path, key_findings: Vec<KeyFinding>) -> Vec<Finding> {
    key_findings
        .into_iter()
        .map(|finding| finding.into_finding(document.to_path_buf()))
        .collect()
}

pub(super) fn admit_screening_from_layer(
    home: &Home,
    document: &std::path::Path,
    global: &Value,
) -> Result<LlmAdmission<LlmEndpoints>, ConfigError> {
    admit_ordered_purpose_from_layer(
        home,
        document,
        global,
        LLM_SCREENING_KEY,
        DEFAULT_LLM_TIMEOUT_SECS,
    )
}

fn admit_ordered_purpose_from_layer(
    home: &Home,
    document: &std::path::Path,
    global: &Value,
    purpose_key: &str,
    default_timeout_secs: u64,
) -> Result<LlmAdmission<LlmEndpoints>, ConfigError> {
    match assess_purpose(home, Some(global), purpose_key) {
        PurposeAssessment::Absent => Ok(LlmAdmission::Unconfigured),
        PurposeAssessment::Invalid(key_findings) => Ok(LlmAdmission::Withheld(
            to_document_findings(document, key_findings),
        )),
        PurposeAssessment::Valid { raw, secrets } => {
            let endpoints =
                parse_ordered_endpoints(raw, purpose_key, default_timeout_secs, secrets.as_ref())?;
            Ok(LlmAdmission::Admitted(Box::new(endpoints)))
        }
    }
}

/// Resolves one single-endpoint `llm.<purpose>` admission (audio transcription)
/// from an already-read global layer document using `<selected INSTRUKT_HOME>/secrets.env`.
pub(super) fn admit_purpose_from_layer(
    home: &Home,
    document: &std::path::Path,
    global: &Value,
    purpose_key: &str,
    default_timeout_secs: u64,
) -> Result<LlmAdmission, ConfigError> {
    match assess_purpose(home, Some(global), purpose_key) {
        PurposeAssessment::Absent => Ok(LlmAdmission::Unconfigured),
        PurposeAssessment::Invalid(key_findings) => Ok(LlmAdmission::Withheld(
            to_document_findings(document, key_findings),
        )),
        PurposeAssessment::Valid { raw, secrets } => {
            let base = join(LLM_KEY, purpose_key);
            let config =
                parse_transcription_endpoint(raw, &base, default_timeout_secs, secrets.as_ref())?;
            Ok(LlmAdmission::Admitted(Box::new(config)))
        }
    }
}

/// Resolves `llm.screening` endpoints in declared order from an effective
/// configuration's value using `<selected INSTRUKT_HOME>/secrets.env`.
pub(super) fn from_effective(
    home: &Home,
    value: &Value,
) -> Result<Option<LlmEndpoints>, ConfigError> {
    match assess_purpose(home, Some(value), LLM_SCREENING_KEY) {
        PurposeAssessment::Absent => Ok(None),
        PurposeAssessment::Invalid(findings) => Err(first_invalid(LLM_SCREENING_KEY, findings)),
        PurposeAssessment::Valid { raw, secrets } => parse_ordered_endpoints(
            raw,
            LLM_SCREENING_KEY,
            DEFAULT_LLM_TIMEOUT_SECS,
            secrets.as_ref(),
        )
        .map(Some),
    }
}

/// Resolves `llm.transcription` from an effective configuration's value using
/// `<selected INSTRUKT_HOME>/secrets.env`.
pub(super) fn from_effective_transcription(
    home: &Home,
    value: &Value,
) -> Result<Option<LlmEndpointConfig>, ConfigError> {
    match assess_purpose(home, Some(value), LLM_TRANSCRIPTION_KEY) {
        PurposeAssessment::Absent => Ok(None),
        PurposeAssessment::Invalid(findings) => Err(first_invalid(LLM_TRANSCRIPTION_KEY, findings)),
        PurposeAssessment::Valid { raw, secrets } => {
            let base = join(LLM_KEY, LLM_TRANSCRIPTION_KEY);
            parse_transcription_endpoint(
                raw,
                &base,
                DEFAULT_TRANSCRIPTION_TIMEOUT_SECS,
                secrets.as_ref(),
            )
            .map(Some)
        }
    }
}

fn first_invalid(purpose_key: &str, findings: Vec<KeyFinding>) -> ConfigError {
    match findings.into_iter().next() {
        Some(first) => ConfigError::InvalidValue {
            key: first.key,
            message: first.message,
        },
        None => ConfigError::InvalidValue {
            key: join(LLM_KEY, purpose_key),
            message: "invalid endpoint declaration".into(),
        },
    }
}

/// Redacts non-reference literal `api_key` values and embedded URL credentials,
/// queries, or fragments across every entry under `llm.*` (sequences, single
/// mappings, rejected bare mappings, and malformed elements) before display or
/// interpolation.
pub(super) fn redact(value: &mut Value) {
    let Some(llm) = value.get_mut(LLM_KEY).and_then(Value::as_mapping_mut) else {
        return;
    };
    for entry in llm.values_mut() {
        redact_value(entry);
    }
}

fn redact_value(entry: &mut Value) {
    match entry {
        Value::Mapping(map) => redact_endpoint_map(map),
        Value::Sequence(seq) => {
            for item in seq {
                redact_value(item);
            }
        }
        _ => {}
    }
}

fn redact_endpoint_map(map: &mut serde_yaml_ng::Mapping) {
    if let Some(api_key) = map.get_mut("api_key")
        && !api_key.is_null()
        && !api_key.as_str().is_some_and(super::is_secret_reference)
    {
        *api_key = Value::String(REDACTED_SECRET_PLACEHOLDER.into());
    }
    if let Some(url_val) = map.get_mut("url")
        && let Some(raw) = url_val.as_str()
        && let Some(redacted) = redact_url(raw, true, REDACTED_SECRET_PLACEHOLDER)
    {
        *url_val = Value::String(redacted);
    }
}

/// Validates the shape of `llm` at `path` (syntax-only for `${NAME}` secret
/// references; secret-file resolution happens at call entry and global validate).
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
        check_purpose_value(entry_value, &purpose, &child, out);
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
    if let Some(entry_value) = map.get(purpose_key) {
        check_purpose_value(entry_value, purpose_key, &join(path, purpose_key), out);
    }
}

fn check_purpose_value(
    value: &Value,
    purpose_key: &str,
    purpose_path: &str,
    out: &mut Vec<KeyFinding>,
) {
    match purpose_cardinality(purpose_key) {
        PurposeCardinality::OrderedList => {
            let Some(seq) = value.as_sequence() else {
                out.push(KeyFinding::new(
                    purpose_path,
                    FindingKind::InvalidValue,
                    EXPECTED_ENDPOINT_LIST,
                ));
                return;
            };
            if seq.is_empty() {
                out.push(KeyFinding::new(
                    purpose_path,
                    FindingKind::InvalidValue,
                    EXPECTED_ENDPOINT_LIST,
                ));
                return;
            }
            for (index, item) in seq.iter().enumerate() {
                check_endpoint(item, &join(purpose_path, &index.to_string()), out);
            }
        }
        PurposeCardinality::Single => {
            if !value.is_null() {
                check_endpoint(value, purpose_path, out);
            }
        }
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
                    .is_some_and(|raw| is_admitted(raw, INGRESS_ENDPOINT))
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
                    out.push(
                        KeyFinding::new(
                            &child,
                            FindingKind::InvalidValue,
                            "credentials must be an exact `${NAME}` secret reference into `~/.instrukt/secrets.env`; store the value with `instrukt secrets set <NAME>`",
                        )
                        .with_door(super::_error::FindingDoor::SecretsSet),
                    );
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

/// Visits every endpoint entry for `purpose_key` with its dotted finding path
/// (`llm.screening.0`, `llm.screening.1`, ... for ordered lists;
/// `llm.transcription` for single-endpoint purposes).
fn for_each_purpose_entry<'a>(
    raw_llm: &'a Value,
    purpose_key: &str,
    mut visit: impl FnMut(String, &'a Value),
) {
    let Some(purpose_raw) = raw_llm.as_mapping().and_then(|map| map.get(purpose_key)) else {
        return;
    };
    let purpose_path = join(LLM_KEY, purpose_key);
    match purpose_cardinality(purpose_key) {
        PurposeCardinality::OrderedList => {
            if let Some(seq) = purpose_raw.as_sequence() {
                for (index, item) in seq.iter().enumerate() {
                    visit(join(&purpose_path, &index.to_string()), item);
                }
            }
        }
        PurposeCardinality::Single => {
            if !purpose_raw.is_null() {
                visit(purpose_path, purpose_raw);
            }
        }
    }
}

fn needs_purpose_secret(raw: &Value, purpose_key: &str) -> bool {
    let mut needed = false;
    for_each_purpose_entry(raw, purpose_key, |_, entry| {
        if entry
            .as_mapping()
            .and_then(|ep| ep.get("api_key"))
            .and_then(Value::as_str)
            .is_some_and(|s| reference(s).is_some())
        {
            needed = true;
        }
    });
    needed
}

pub(super) fn needs_secret_snapshot(raw: &Value) -> bool {
    KNOWN_PURPOSES
        .iter()
        .any(|purpose| needs_purpose_secret(raw, purpose))
}

/// Checks whether `global` provides a valid `llm.screening` configuration
/// (including optional `${NAME}` secret resolution against `home` for every
/// entry). Returns `None` when ready, or a `TodosNeedScreening` finding at
/// `modules.todos` naming the repair doors without disclosing secret values.
pub(super) fn todos_screening_finding(home: &Home, global: Option<&Value>) -> Option<KeyFinding> {
    match assess_purpose(home, global, LLM_SCREENING_KEY) {
        PurposeAssessment::Absent => Some(KeyFinding::new(
            "modules.todos",
            FindingKind::TodosNeedScreening,
            "todos require global `llm.screening` configuration; configure it with `instrukt config patch --global` (and store any referenced API key with `instrukt secrets set <NAME>`)",
        )),
        PurposeAssessment::Invalid(findings) => {
            let detail = findings
                .iter()
                .map(|f| format!("{}: {}", f.key, f.message))
                .collect::<Vec<_>>()
                .join("; ");
            Some(KeyFinding::new(
                "modules.todos",
                FindingKind::TodosNeedScreening,
                format!(
                    "todos require a valid global `llm.screening` configuration ({detail}); fix it with `instrukt config patch --global` or `instrukt secrets set <NAME>`"
                ),
            ))
        }
        PurposeAssessment::Valid { .. } => None,
    }
}

/// Whether `finding` withholds todos admission while leaving the rest of the
/// global layer admitted.
pub fn withholds_todos(finding: &Finding) -> bool {
    finding.kind == FindingKind::TodosNeedScreening
}

/// Whether this computer serves the todo list of the project that `layer`
/// declares, so that the list's needs are this computer's. One that cannot be
/// told counts as its own.
pub(super) fn serves_list(home: &Home, global: Option<&Value>, layer: Option<&Value>) -> bool {
    let project = layer
        .and_then(|layer| layer.get("project")?.as_str())
        .and_then(|project| ProjectSlug::parse(project).ok());
    serves_project(home, global, project.as_ref())
}

fn serves_project(home: &Home, global: Option<&Value>, project: Option<&ProjectSlug>) -> bool {
    let build_computer = global
        .and_then(|global| global.get("runner")?.get("build_computer")?.as_bool())
        .unwrap_or(false);
    let Some(project) = project else {
        return true;
    };
    crate::todo_lists::served_here(home, build_computer, project).unwrap_or_else(|error| {
        tracing::debug!(event = "todo_list_keeper_unread", %project, %error);
        true
    })
}

/// Checks whether `modules.todos` has its required valid global `llm.screening`
/// configuration for `(home, repo_root)`. Returns `None` when todos are off or
/// `llm.screening` is ready; otherwise returns the `TodosNeedScreening` finding.
pub fn validate_todos_screening(
    home: &Home,
    repo_root: Option<&std::path::Path>,
) -> Result<Option<Finding>, ConfigError> {
    let served = super::_admitted::served(home);
    let global = match &served {
        Some(admitted) => admitted.global_layer().cloned(),
        None => read_usable(home, &Layer::Global)?,
    };
    let admitted = served
        .as_ref()
        .and_then(|admitted| admitted.layer(repo_root));
    let (todos_on, serves) = if let Some(config) = admitted {
        let project = config.project()?;
        (
            config.module_enabled(super::Module::Todos)?,
            serves_project(home, global.as_ref(), project.as_ref()),
        )
    } else {
        let project = match repo_root {
            Some(root) => read_project_usable(home, root, global.as_ref())?,
            None => None,
        };
        let effective = effective_value(global.as_ref(), project.as_ref())?;
        (
            effective_todos_on(&effective),
            serves_list(home, global.as_ref(), project.as_ref()),
        )
    };
    if !todos_on || !serves {
        return Ok(None);
    }
    let Some(finding) = todos_screening_finding(home, global.as_ref()) else {
        return Ok(None);
    };
    let document = repo_root
        .map(|root| root.join(super::CONFIG_FILE_NAME))
        .unwrap_or_else(|| home.global_config());
    Ok(Some(finding.into_finding(document)))
}

/// Why this computer cannot screen what reaches a todo list it keeps, if it
/// cannot.
pub fn unmet_todos_screening(home: &Home) -> Result<Option<String>, ConfigError> {
    let global = match super::_admitted::served(home) {
        Some(admitted) => admitted.global_layer().cloned(),
        None => read_usable(home, &Layer::Global)?,
    };
    Ok(todos_screening_finding(home, global.as_ref())
        .map(|finding| finding.into_finding(home.global_config()).message))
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
        if effective_todos_on(&selected) && serves_list(home, Some(global), project_value.as_ref())
        {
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
    for_each_purpose_entry(value, purpose_key, |entry_path, entry| {
        let Some(ref_text) = entry
            .as_mapping()
            .and_then(|ep| ep.get("api_key"))
            .and_then(Value::as_str)
        else {
            return;
        };
        let Some(var_name) = reference(ref_text) else {
            return;
        };
        if let Err(error) = secrets.resolve(ref_text) {
            out.push(
                KeyFinding::new(
                    &join(&entry_path, "api_key"),
                    FindingKind::Missing,
                    format!("{error}; store it with `instrukt secrets set {var_name}`"),
                )
                .with_door(super::_error::FindingDoor::SecretsSet),
            );
        }
    });
}

/// Checks at call entry and validation that every optional `llm.<purpose>`
/// `api_key` `${NAME}` reference resolves to a non-blank value in
/// `<selected INSTRUKT_HOME>/secrets.env`.
pub(super) fn check_secrets(value: &Value, secrets: &SecretSnapshot, out: &mut Vec<KeyFinding>) {
    for purpose in KNOWN_PURPOSES {
        check_purpose_secrets(value, purpose, secrets, out);
    }
}

/// OpenAI-compatible chat-completions endpoint entry tried in declared failover order.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ScreeningEndpointWire {
    /// Base URL of an OpenAI-compatible chat-completions service (`https://...`, or loopback `http://...`) with no embedded credentials, query, or fragment.
    #[schemars(extend("format" = "uri"))]
    url: String,
    /// Non-empty model identifier served by the endpoint. Bring a plain model with no built-in search or browsing; instrukt performs no runtime check on which model is configured.
    #[schemars(regex(pattern = NON_BLANK_PATTERN))]
    model: String,
    /// Optional API key for this screening endpoint (omit for local servers that need no key)
    #[serde(default)]
    #[schemars(transform = global_secret_field)]
    api_key: Option<String>,
    /// Per-request HTTP timeout in whole seconds.
    #[serde(default)]
    #[schemars(
        range(min = MIN_LLM_TIMEOUT_SECS, max = MAX_LLM_TIMEOUT_SECS),
        extend("default" = DEFAULT_LLM_TIMEOUT_SECS)
    )]
    timeout: Option<u64>,
}

/// OpenAI-compatible audio transcription endpoint (`POST {url}/audio/transcriptions`) used for company voice messages. Voice audio leaves the computer when a cloud endpoint is configured; a local server keeps audio on the computer.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct TranscriptionEndpointWire {
    /// Base URL of an OpenAI-compatible audio transcription service (`https://...`, or loopback `http://...`) with no embedded credentials, query, or fragment. Inside an isolated company guest, loopback is the guest's own, so a host-box speech server is reachable only over `https://`.
    #[schemars(extend("format" = "uri"))]
    url: String,
    /// Non-empty speech-to-text model identifier served by the endpoint.
    #[schemars(regex(pattern = NON_BLANK_PATTERN))]
    model: String,
    /// Optional API key for the transcription endpoint (omit for local servers that need no key)
    #[serde(default)]
    #[schemars(transform = global_secret_field)]
    api_key: Option<String>,
    /// Per-request HTTP timeout in whole seconds.
    #[serde(default)]
    #[schemars(
        range(min = MIN_LLM_TIMEOUT_SECS, max = MAX_LLM_TIMEOUT_SECS),
        extend("default" = DEFAULT_TRANSCRIPTION_TIMEOUT_SECS)
    )]
    timeout: Option<u64>,
}

/// Direct capability-free LLM endpoints keyed by internal purpose (global layer only).
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct LlmWire {
    /// Non-empty ordered failover list of OpenAI-compatible chat-completions endpoints used by capability-free calls and `instrukt is-safe` (a single endpoint is a one-entry list; every configured entry may receive complete prompts).
    #[serde(default)]
    #[schemars(length(min = 1))]
    screening: Option<Vec<ScreeningEndpointWire>>,
    /// OpenAI-compatible audio transcription endpoint (`POST {url}/audio/transcriptions`) used for company voice messages. Voice audio leaves the computer when a cloud endpoint is configured; a local server keeps audio on the computer.
    #[serde(default)]
    transcription: Option<TranscriptionEndpointWire>,
}

/// JSON Schema describing `llm`, `llm.screening`, and `llm.transcription` in
/// the global layer.
pub(super) fn json_schema() -> serde_json::Value {
    schema_for::<LlmWire>()
}

fn single_purpose_mapping(purpose_key: &str, value: Value) -> Value {
    let mut map = serde_yaml_ng::Mapping::new();
    map.insert(Value::String(purpose_key.to_owned()), value);
    Value::Mapping(map)
}

fn parse_ordered_endpoints(
    raw: &Value,
    purpose_key: &str,
    default_timeout_secs: u64,
    secrets: Option<&SecretSnapshot>,
) -> Result<LlmEndpoints, ConfigError> {
    let purpose_path = join(LLM_KEY, purpose_key);
    let wire: LlmWire = serde_yaml_ng::from_value(single_purpose_mapping(purpose_key, raw.clone()))
        .map_err(|_| ConfigError::InvalidValue {
            key: purpose_path.clone(),
            message: EXPECTED_ENDPOINT_LIST.into(),
        })?;
    let items = wire.screening.ok_or_else(|| ConfigError::InvalidValue {
        key: purpose_path.clone(),
        message: EXPECTED_ENDPOINT_LIST.into(),
    })?;
    let mut endpoints = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let entry_path = join(&purpose_path, &index.to_string());
        endpoints.push(parse_endpoint_fields(
            item.url,
            item.model,
            item.api_key,
            item.timeout,
            &entry_path,
            default_timeout_secs,
            secrets,
        )?);
    }
    LlmEndpoints::from_non_empty(endpoints).ok_or_else(|| ConfigError::InvalidValue {
        key: purpose_path,
        message: EXPECTED_ENDPOINT_LIST.into(),
    })
}

fn parse_transcription_endpoint(
    raw: &Value,
    base: &str,
    default_timeout_secs: u64,
    secrets: Option<&SecretSnapshot>,
) -> Result<LlmEndpointConfig, ConfigError> {
    let wire: LlmWire =
        serde_yaml_ng::from_value(single_purpose_mapping(LLM_TRANSCRIPTION_KEY, raw.clone()))
            .map_err(|_| ConfigError::InvalidValue {
                key: base.to_owned(),
                message: "expected a valid endpoint mapping".into(),
            })?;
    let item = wire
        .transcription
        .ok_or_else(|| ConfigError::InvalidValue {
            key: base.to_owned(),
            message: "expected a valid endpoint mapping".into(),
        })?;
    parse_endpoint_fields(
        item.url,
        item.model,
        item.api_key,
        item.timeout,
        base,
        default_timeout_secs,
        secrets,
    )
}

fn parse_endpoint_fields(
    url_raw: String,
    model_raw: String,
    api_key_raw: Option<String>,
    timeout_raw: Option<u64>,
    base: &str,
    default_timeout_secs: u64,
    secrets: Option<&SecretSnapshot>,
) -> Result<LlmEndpointConfig, ConfigError> {
    let url = url::Url::parse(url_raw.trim()).map_err(|err| ConfigError::InvalidValue {
        key: join(base, "url"),
        message: err.to_string(),
    })?;
    let api_key = match api_key_raw {
        Some(ref_text) => {
            let secrets = secrets.ok_or_else(|| ConfigError::InvalidValue {
                key: join(base, "api_key"),
                message: "missing secrets snapshot".into(),
            })?;
            Some(SecretValue::new(secrets.resolve(&ref_text)?))
        }
        None => None,
    };
    let timeout_secs = match timeout_raw {
        Some(seconds) if (MIN_LLM_TIMEOUT_SECS..=MAX_LLM_TIMEOUT_SECS).contains(&seconds) => {
            seconds
        }
        Some(_) => {
            return Err(ConfigError::InvalidValue {
                key: join(base, "timeout"),
                message: format!(
                    "expected an integer timeout from {MIN_LLM_TIMEOUT_SECS} to {MAX_LLM_TIMEOUT_SECS} seconds"
                ),
            });
        }
        None => default_timeout_secs,
    };
    Ok(LlmEndpointConfig {
        url,
        model: model_raw.trim().to_owned(),
        api_key,
        timeout: Duration::from_secs(timeout_secs),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GLOBAL_SCHEMA_VERSION, LayerKind, set_secret};
    use crate::home::Opening;

    #[test]
    fn check_accepts_https_and_loopback_ordered_screening_list() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  - url: 'https://api.example.com/v1'\n    model: plain-model\n    api_key: null\n  - url: 'http://127.0.0.1:1234/v1'\n    model: local-model\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn check_rejects_bare_mapping_screening() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  url: 'http://127.0.0.1:1234/v1'\n  model: plain\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(
            findings
                .iter()
                .any(|f| f.key == "llm.screening" && f.kind == FindingKind::InvalidValue),
            "findings={findings:?}"
        );
    }

    #[test]
    fn check_rejects_empty_screening_list() {
        let doc: Value = serde_yaml_ng::from_str("screening: []\n").unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(
            findings
                .iter()
                .any(|f| f.key == "llm.screening" && f.kind == FindingKind::InvalidValue),
            "findings={findings:?}"
        );
    }

    #[test]
    fn check_rejects_null_screening() {
        let doc: Value = serde_yaml_ng::from_str("screening: null\n").unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(
            findings
                .iter()
                .any(|f| f.key == "llm.screening" && f.kind == FindingKind::InvalidValue),
            "findings={findings:?}"
        );
    }

    #[test]
    fn check_rejects_non_mapping_screening_element() {
        let doc: Value = serde_yaml_ng::from_str("screening:\n  - 'not-a-mapping'\n").unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(
            findings
                .iter()
                .any(|f| f.key == "llm.screening.0" && f.kind == FindingKind::InvalidValue),
            "findings={findings:?}"
        );
    }

    #[test]
    fn check_rejects_non_loopback_http_url_with_entry_index() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  - url: 'http://127.0.0.1:1234/v1'\n    model: ok\n  - url: 'http://remote.example.com/v1'\n    model: plain-model\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.1.url"));
    }

    #[test]
    fn check_rejects_url_with_embedded_credentials_without_disclosing_password() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  - url: 'https://user:pass-leak@api.example.com/v1'\n    model: plain-model\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.0.url"));
        assert!(findings.iter().all(|f| !f.message.contains("pass-leak")));
    }

    #[test]
    fn check_accepts_screening_timeout_within_bounds() {
        let ok_doc: Value = serde_yaml_ng::from_str(&format!(
            "screening:\n  - url: http://127.0.0.1:1234/v1\n    model: plain\n    timeout: {DEFAULT_LLM_TIMEOUT_SECS}\n"
        ))
        .unwrap();
        let mut findings = Vec::new();
        check(&ok_doc, LLM_KEY, &mut findings);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn check_rejects_screening_timeout_below_min() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  - url: http://127.0.0.1:1234/v1\n    model: plain\n    timeout: 0\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.0.timeout"));
    }

    #[test]
    fn check_rejects_screening_timeout_above_max() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  - url: http://127.0.0.1:1234/v1\n    model: plain\n    timeout: 601\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.0.timeout"));
    }

    #[test]
    fn check_rejects_non_integer_screening_timeout() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  - url: http://127.0.0.1:1234/v1\n    model: plain\n    timeout: '45'\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.0.timeout"));
    }

    #[test]
    fn check_rejects_blank_screening_model() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  - url: http://127.0.0.1:1234/v1\n    model: '   '\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.0.model"));
    }

    #[test]
    fn check_rejects_unknown_screening_entry_field() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  - url: http://127.0.0.1:1234/v1\n    model: plain\n    max_context_tokens: 8192\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| {
            f.key == "llm.screening.0.max_context_tokens" && f.kind == FindingKind::UnknownKey
        }));
    }

    #[test]
    fn check_rejects_literal_api_key_without_disclosing_value() {
        let doc: Value = serde_yaml_ng::from_str(
            "screening:\n  - url: http://127.0.0.1:1234/v1\n    model: plain\n    api_key: sk-literal-secret\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc, LLM_KEY, &mut findings);
        assert!(findings.iter().any(|f| f.key == "llm.screening.0.api_key"));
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
    fn llm_is_refused_in_project_and_company_layers() {
        let project_doc: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nllm:\n  screening:\n    - url: http://127.0.0.1:1234/v1\n      model: m\n",
            crate::config::PROJECT_SCHEMA_VERSION
        ))
        .unwrap();
        let project_findings = crate::config::_schema::check(&project_doc, LayerKind::Project);
        assert!(
            project_findings
                .iter()
                .any(|f| f.key == "llm" && f.kind == FindingKind::NotPermittedInLayer)
        );

        let company_doc: Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\ncompany: acme\nllm:\n  screening:\n    - url: http://127.0.0.1:1234/v1\n      model: m\n",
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
    fn redact_scrubs_ordered_screening_list_skipping_non_mapping_elements() {
        let mut doc: Value = serde_yaml_ng::from_str(
            "\
llm:
  screening:
    - url: https://user:url-secret@api.example.com:8443/v1?token=q-secret#frag
      model: first
      api_key: literal-key-0
    - 'malformed-scalar-element'
    - url: http://127.0.0.1:1234/v1
      model: second
      api_key: '${SCREENING_KEY}'
",
        )
        .unwrap();
        redact(&mut doc);
        assert_eq!(
            doc["llm"]["screening"][0]["url"].as_str(),
            Some("https://api.example.com:8443/v1")
        );
        assert_eq!(
            doc["llm"]["screening"][0]["api_key"].as_str(),
            Some(REDACTED_SECRET_PLACEHOLDER)
        );
        assert_eq!(
            doc["llm"]["screening"][2]["api_key"].as_str(),
            Some("${SCREENING_KEY}")
        );
    }

    #[test]
    fn redact_scrubs_singleton_transcription_mapping() {
        let mut doc: Value = serde_yaml_ng::from_str(
            "\
llm:
  transcription:
    url: https://user:stt-pass@stt.example.com/v1?k=secret#frag
    model: whisper
    api_key: literal-stt-secret
",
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
    fn redact_scrubs_rejected_bare_mapping_screening() {
        let mut doc: Value = serde_yaml_ng::from_str(
            "llm:\n  screening:\n    url: https://u:p@bad.example.test/v1?s=1#f\n    model: m\n    api_key: literal-bare\n",
        )
        .unwrap();
        redact(&mut doc);
        assert_eq!(
            doc["llm"]["screening"]["url"].as_str(),
            Some("https://bad.example.test/v1")
        );
        assert_eq!(
            doc["llm"]["screening"]["api_key"].as_str(),
            Some(REDACTED_SECRET_PLACEHOLDER)
        );
    }

    #[test]
    fn inspect_global_screening_preserves_declared_order_and_duplicates() {
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Read);
        set_secret(&home, "SHARED_KEY", "sk-shared-synth").unwrap();
        let yaml = format!(
            "\
schema_version: {GLOBAL_SCHEMA_VERSION}
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: dup-model
      api_key: '${{SHARED_KEY}}'
      timeout: 15
    - url: http://127.0.0.1:11434/v1
      model: dup-model
      api_key: '${{SHARED_KEY}}'
      timeout: 30
    - url: https://cloud.example.test/v1
      model: cloud-model
"
        );
        crate::fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
        let LlmAdmission::Admitted(endpoints) = inspect_global_screening(&home).unwrap() else {
            panic!("expected admitted screening endpoints");
        };
        assert_eq!(endpoints.len(), 3);
        assert_eq!(endpoints.as_slice()[0].model, "dup-model");
        assert_eq!(endpoints.as_slice()[0].timeout, Duration::from_secs(15));
        assert_eq!(endpoints.as_slice()[1].model, "dup-model");
        assert_eq!(endpoints.as_slice()[1].timeout, Duration::from_secs(30));
        assert_eq!(endpoints.as_slice()[2].model, "cloud-model");
        assert_eq!(
            endpoints.as_slice()[2].timeout,
            Duration::from_secs(DEFAULT_LLM_TIMEOUT_SECS)
        );
    }

    #[test]
    fn effective_configuration_exposes_admitted_screening_endpoints_in_order() {
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Read);
        let yaml = format!(
            "\
schema_version: {GLOBAL_SCHEMA_VERSION}
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: primary-model
    - url: https://cloud.example.test/v1
      model: fallback-model
"
        );
        crate::fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
        let LlmAdmission::Admitted(admitted) = inspect_global_screening(&home).unwrap() else {
            panic!("expected admitted screening endpoints");
        };
        let cfg = crate::config::Configuration::load_global(&home).unwrap();
        let effective = cfg.llm_screening().unwrap().unwrap();
        assert_eq!(effective, *admitted);
    }

    #[test]
    fn inspect_global_screening_withholds_whole_purpose_when_fallback_secret_is_missing() {
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Read);
        let broken = format!(
            "\
schema_version: {GLOBAL_SCHEMA_VERSION}
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: primary-ok
    - url: https://cloud.example.test/v1
      model: fallback-missing-secret
      api_key: '${{UNSET_KEY}}'
"
        );
        crate::fsx::atomic_write(&home.global_config(), broken.as_bytes()).unwrap();
        let screening = inspect_global_screening(&home).unwrap();
        assert!(matches!(
            screening,
            LlmAdmission::Withheld(ref findings)
                if findings.iter().any(|f| f.key == "llm.screening.1.api_key")
        ));
    }

    #[test]
    fn todos_screening_finding_fires_when_fallback_entry_is_invalid() {
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Read);
        let broken = format!(
            "\
schema_version: {GLOBAL_SCHEMA_VERSION}
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: primary-ok
    - url: https://cloud.example.test/v1
      model: fallback-missing-secret
      api_key: '${{UNSET_KEY}}'
"
        );
        let global_val: Value = serde_yaml_ng::from_str(&broken).unwrap();
        let todos_finding = todos_screening_finding(&home, Some(&global_val)).unwrap();
        assert_eq!(todos_finding.kind, FindingKind::TodosNeedScreening);
    }

    #[test]
    fn inspect_global_transcription_stays_admitted_when_screening_is_withheld() {
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Read);
        let broken = format!(
            "\
schema_version: {GLOBAL_SCHEMA_VERSION}
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: primary-ok
    - url: https://cloud.example.test/v1
      model: fallback-missing-secret
      api_key: '${{UNSET_KEY}}'
  transcription:
    url: http://127.0.0.1:8000/v1
    model: whisper
"
        );
        crate::fsx::atomic_write(&home.global_config(), broken.as_bytes()).unwrap();
        assert!(matches!(
            inspect_global_transcription(&home).unwrap(),
            LlmAdmission::Admitted(_)
        ));
    }

    #[test]
    fn ordinary_opening_propagates_older_schema_for_v17_screening() {
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let v17 = "\
schema_version: 17
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: legacy-model
";
        let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Read);
        crate::fsx::atomic_write(&home.global_config(), v17.as_bytes()).unwrap();

        let err = inspect_global_screening(&home).unwrap_err();
        assert!(
            matches!(err, ConfigError::OlderSchema { found: 17, .. }),
            "err={err:?}"
        );
        let err = crate::config::Admitted::load(&home).unwrap_err();
        assert!(
            matches!(
                err,
                crate::config::AdmissionError::Config(ConfigError::OlderSchema { found: 17, .. })
            ),
            "err={err:?}"
        );
    }

    #[test]
    fn diagnostic_opening_converts_v17_screening_in_memory_without_writing_disk() {
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let v17 = "\
schema_version: 17
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: legacy-model
";
        let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Diagnostic);
        crate::fsx::atomic_write(&home.global_config(), v17.as_bytes()).unwrap();

        let LlmAdmission::Admitted(endpoints) = inspect_global_screening(&home).unwrap() else {
            panic!("expected converted admission under Diagnostic");
        };
        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints.as_slice()[0].model, "legacy-model");
        assert_eq!(std::fs::read_to_string(home.global_config()).unwrap(), v17);
    }

    #[test]
    fn boundary_opening_converts_v17_screening_in_memory_without_writing_disk() {
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let v17 = "\
schema_version: 17
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: legacy-model
";
        let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Boundary);
        crate::fsx::atomic_write(&home.global_config(), v17.as_bytes()).unwrap();

        let LlmAdmission::Admitted(endpoints) = inspect_global_screening(&home).unwrap() else {
            panic!("expected converted admission under Boundary");
        };
        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints.as_slice()[0].model, "legacy-model");
        assert_eq!(std::fs::read_to_string(home.global_config()).unwrap(), v17);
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
    fn todos_screening_finding_ignores_invalid_transcription() {
        let home = Home::at_user_home(std::path::PathBuf::from("/nonexistent/instrukt-pure-test"));
        let global: Value = serde_yaml_ng::from_str(
            "llm:\n  screening:\n    - url: http://127.0.0.1:1234/v1\n      model: plain\n  transcription:\n    url: http://remote.example.com/v1\n    model: whisper\n",
        )
        .unwrap();
        assert!(todos_screening_finding(&home, Some(&global)).is_none());
    }
}
