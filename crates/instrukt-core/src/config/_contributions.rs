//! Outside contribution intake settings
//! (`project/instrukt/spec/domain/configuration`, "Outside contributions";
//! `project/instrukt/spec/feature/configuration/layered-configuration`,
//! "Outside contribution settings").
//!
//! `github.contribution_bar` (project-only) declares the committed contribution
//! bar with no default size limit; `runner.contribution_hosts` (global-only)
//! designates the serving computer for sweep-only intake. Validation and
//! admission isolate intake findings so unrelated configuration and ordinary
//! review remain usable.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;
use serde_yaml_ng::Value;

use super::_error::{ConfigError, Finding, FindingKind};
use super::_interpolate::{contains_reference, join, key_text};
use super::_review::entry_reaches_project;
use super::_schema::{DEFAULT_GITHUB_API_URL, KeyFinding};
use super::_validate::todos_on;
use super::_webhooks::{WebhookProtocol, parse as parse_webhooks, reacting};
use crate::event_type::TypePattern;
use crate::github::Bot;
use crate::home::Home;
use crate::ids::ProjectSlug;
use crate::index::{DroppedEntry, GlobalIndex, IndexEntry, IndexScope};
use crate::machine::MachineId;
use crate::publication::PublishedRecord;
use crate::subscription::{SubscriptionHome, subscriber_patterns};

/// The project-layer key declaring a project's outside contribution bar.
pub const CONTRIBUTION_BAR_KEY: &str = "github.contribution_bar";

/// The global-layer key mapping project slugs to serving computer identities
/// for sweep-only outside contribution intake.
pub const CONTRIBUTION_HOSTS_KEY: &str = "runner.contribution_hosts";

const REQUIRED_BAR_FIELDS: [&str; 5] = [
    "max_changed_bytes",
    "required_headings",
    "protected_paths",
    "judged_requirements",
    "dependency_bots",
];

/// One safe repository-relative protected path in `github.contribution_bar`:
/// either an exact file path or a directory prefix ending in `/`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ProtectedPath {
    File(String),
    DirPrefix(String),
}

/// Why a `protected_paths` entry is not a valid repository-relative path or
/// directory prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectedPathRefusal {
    Empty,
    Absolute,
    Backslash,
    ControlChars,
    EmptySegment,
    CurrentOrParentDir,
    GitDirectory,
}

impl ProtectedPathRefusal {
    fn reason(self) -> &'static str {
        match self {
            Self::Empty => "is empty",
            Self::Absolute => "must be repository-relative, not absolute",
            Self::Backslash => "must use `/` path separators",
            Self::ControlChars => "contains control characters",
            Self::EmptySegment => "contains an empty path segment",
            Self::CurrentOrParentDir => "must not contain `.` or `..` segments",
            Self::GitDirectory => "must not target `.git`",
        }
    }
}

impl fmt::Display for ProtectedPathRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

impl ProtectedPath {
    /// Parses one repository-relative file path or directory prefix ending in `/`.
    pub fn parse(raw: &str) -> Result<Self, ProtectedPathRefusal> {
        if raw.is_empty() {
            return Err(ProtectedPathRefusal::Empty);
        }
        if raw.starts_with('/') {
            return Err(ProtectedPathRefusal::Absolute);
        }
        if raw.contains('\\') {
            return Err(ProtectedPathRefusal::Backslash);
        }
        if raw.chars().any(char::is_control) {
            return Err(ProtectedPathRefusal::ControlChars);
        }
        let (is_dir, body) = match raw.strip_suffix('/') {
            Some(prefix) => (true, prefix),
            None => (false, raw),
        };
        if body.is_empty() {
            return Err(ProtectedPathRefusal::EmptySegment);
        }
        let mut first = true;
        for segment in body.split('/') {
            if segment.is_empty() {
                return Err(ProtectedPathRefusal::EmptySegment);
            }
            if segment == "." || segment == ".." {
                return Err(ProtectedPathRefusal::CurrentOrParentDir);
            }
            if first && segment.eq_ignore_ascii_case(".git") {
                return Err(ProtectedPathRefusal::GitDirectory);
            }
            first = false;
        }
        Ok(if is_dir {
            Self::DirPrefix(raw.to_owned())
        } else {
            Self::File(raw.to_owned())
        })
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::File(path) | Self::DirPrefix(path) => path,
        }
    }

    pub fn is_dir_prefix(&self) -> bool {
        matches!(self, Self::DirPrefix(_))
    }

    /// Whether repository-relative `repo_path` matches this protected file or
    /// falls under this protected directory prefix.
    pub fn matches(&self, repo_path: &str) -> bool {
        match self {
            Self::File(path) => repo_path == path,
            Self::DirPrefix(prefix) => repo_path.starts_with(prefix),
        }
    }
}

impl TryFrom<String> for ProtectedPath {
    type Error = ProtectedPathRefusal;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<ProtectedPath> for String {
    fn from(value: ProtectedPath) -> Self {
        match value {
            ProtectedPath::File(s) | ProtectedPath::DirPrefix(s) => s,
        }
    }
}

impl fmt::Display for ProtectedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The committed outside contribution bar declared at `github.contribution_bar`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributionBar {
    /// Maximum changed bytes across a contribution diff (positive integer,
    /// unit: bytes, no default).
    pub max_changed_bytes: u64,
    /// Exact required template headings in the pull request description.
    pub required_headings: Vec<String>,
    /// Protected repository-relative file paths and directory prefixes (`/`).
    pub protected_paths: Vec<ProtectedPath>,
    /// Project-specific judged requirements evaluated after the mechanical bar.
    pub judged_requirements: Vec<String>,
    /// Stable GitHub bot identities for dependency automation.
    pub dependency_bots: Vec<Bot>,
}

/// Admission state of outside contribution intake for one published project.
/// Distinguishes an absent declaration from a declared-but-withheld one so
/// raw-route guards and diagnostics never mistake a withheld bar for intake off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContributionAdmission {
    /// Project layer does not declare `github.contribution_bar`.
    Absent,
    /// Committed bar admitted on `serving_computer` for `repository`.
    Admitted {
        bar: Box<ContributionBar>,
        serving_computer: MachineId,
        repository: String,
    },
    /// Project layer declares `github.contribution_bar`, but one or more
    /// findings withhold intake on this computer.
    Withheld { findings: Vec<Finding> },
}

impl ContributionAdmission {
    /// Whether the project declared `github.contribution_bar` (admitted or
    /// withheld).
    pub fn is_declared(&self) -> bool {
        !matches!(self, Self::Absent)
    }

    pub fn is_admitted(&self) -> bool {
        matches!(self, Self::Admitted { .. })
    }

    pub fn bar(&self) -> Option<&ContributionBar> {
        match self {
            Self::Admitted { bar, .. } => Some(bar),
            Self::Absent | Self::Withheld { .. } => None,
        }
    }

    pub fn serving_computer(&self) -> Option<&MachineId> {
        match self {
            Self::Admitted {
                serving_computer, ..
            } => Some(serving_computer),
            Self::Absent | Self::Withheld { .. } => None,
        }
    }

    pub fn repository(&self) -> Option<&str> {
        match self {
            Self::Admitted { repository, .. } => Some(repository),
            Self::Absent | Self::Withheld { .. } => None,
        }
    }

    pub fn findings(&self) -> &[Finding] {
        match self {
            Self::Withheld { findings } => findings,
            Self::Absent | Self::Admitted { .. } => &[],
        }
    }
}

/// One active published procedure subscription that conflicts with raw GitHub
/// webhook isolation for a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawRouteConflict {
    pub domain: String,
    pub procedure: String,
    pub pattern: String,
}

/// Result of verifying that no active procedure subscription reaching a project
/// can receive raw GitHub webhook events from that project's GitHub-verified
/// sources (`domain/configuration`, "Outside contributions").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawRouteReadiness {
    Ready,
    Conflict(Vec<RawRouteConflict>),
    Uncertain(String),
}

/// Whether `project_value` declares `github.contribution_bar` (valid or not).
pub(crate) fn declared(project_value: &Value) -> bool {
    project_value
        .get("github")
        .and_then(|github| github.get("contribution_bar"))
        .is_some()
}

/// Whether `finding` withholds outside contribution intake while leaving
/// unrelated modules and ordinary review effective.
pub fn withholds_contributions(finding: &Finding) -> bool {
    finding.kind == FindingKind::ContributionIntakeNotReady
        || (finding.kind != FindingKind::NotPermittedInLayer
            && (is_key_or_child(&finding.key, CONTRIBUTION_BAR_KEY)
                || is_key_or_child(&finding.key, CONTRIBUTION_HOSTS_KEY)))
}

/// Whether a global-layer finding withholds only outside contribution host
/// settings while leaving the rest of the global layer admitted.
pub(super) fn withholds_global_contributions(finding: &Finding) -> bool {
    finding.kind != FindingKind::NotPermittedInLayer
        && (is_key_or_child(&finding.key, CONTRIBUTION_HOSTS_KEY)
            || finding.kind == FindingKind::ContributionIntakeNotReady)
}

fn is_key_or_child(key: &str, prefix: &str) -> bool {
    key == prefix
        || key
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// Structural schema check for project-only `github.contribution_bar`.
pub(super) fn check_bar(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping with `max_changed_bytes`, `required_headings`, `protected_paths`, `judged_requirements` and `dependency_bots`",
        ));
        return;
    };
    for field in REQUIRED_BAR_FIELDS {
        if !map.contains_key(field) {
            let message = if field == "max_changed_bytes" {
                "missing; declare a positive integer changed-byte allowance in bytes (no default)"
            } else {
                "missing"
            };
            out.push(KeyFinding::new(
                &join(path, field),
                FindingKind::Missing,
                message,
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
            "max_changed_bytes" => check_max_changed_bytes(child, &child_path, out),
            "required_headings" => {
                check_exact_single_line_list(child, &child_path, "required heading", true, out)
            }
            "protected_paths" => check_protected_paths(child, &child_path, out),
            "judged_requirements" => {
                check_exact_single_line_list(child, &child_path, "judged requirement", false, out)
            }
            "dependency_bots" => check_dependency_bots(child, &child_path, out),
            _ => out.push(KeyFinding::new(
                &child_path,
                FindingKind::UnknownKey,
                "unknown key",
            )),
        }
    }
}

fn check_max_changed_bytes(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    if value.as_u64().is_none_or(|bytes| bytes < 1) {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a positive integer in bytes (at least 1; no default)",
        ));
    }
}

fn check_exact_single_line_list(
    value: &Value,
    path: &str,
    label: &str,
    exact_trim: bool,
    out: &mut Vec<KeyFinding>,
) {
    let Some(items) = value.as_sequence() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            format!("expected a list of {label} strings"),
        ));
        return;
    };
    let mut seen = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = join(path, &index.to_string());
        let Some(text) = item.as_str() else {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                format!("expected a {label} string"),
            ));
            continue;
        };
        if text.trim().is_empty() {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                format!("{label} must not be empty"),
            ));
            continue;
        }
        if exact_trim && text != text.trim() {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                format!("{label} `{text}` must not have leading or trailing whitespace"),
            ));
            continue;
        }
        if text.chars().any(char::is_control) {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                format!("{label} must be a single line without control characters"),
            ));
            continue;
        }
        if contains_reference(text) {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                "interpolation references (`${...}` or `{...}`) are not permitted in `github.contribution_bar`",
            ));
            continue;
        }
        if !seen.insert(text) {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                format!("duplicate {label} `{text}`"),
            ));
        }
    }
}

fn check_protected_paths(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(items) = value.as_sequence() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a list of repository-relative file paths or directory prefixes ending in `/`",
        ));
        return;
    };
    let mut seen = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = join(path, &index.to_string());
        let Some(text) = item.as_str() else {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                "expected a repository-relative path string",
            ));
            continue;
        };
        if contains_reference(text) {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                "interpolation references (`${...}` or `{...}`) are not permitted in `github.contribution_bar`",
            ));
            continue;
        }
        if let Err(refusal) = ProtectedPath::parse(text) {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                format!("protected path `{text}` {refusal}"),
            ));
            continue;
        }
        if !seen.insert(text) {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                format!("duplicate protected path `{text}`"),
            ));
        }
    }
}

fn check_dependency_bots(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(items) = value.as_sequence() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a list of dependency bot identities (`{id, node_id, login}`)",
        ));
        return;
    };
    let mut seen_ids = BTreeSet::new();
    let mut seen_nodes = BTreeSet::new();
    let mut seen_logins = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = join(path, &index.to_string());
        let Some(map) = item.as_mapping() else {
            out.push(KeyFinding::new(
                &item_path,
                FindingKind::InvalidValue,
                "expected a mapping with `id`, `node_id` and `login`",
            ));
            continue;
        };
        for field in ["id", "node_id", "login"] {
            if !map.contains_key(field) {
                out.push(KeyFinding::new(
                    &join(&item_path, field),
                    FindingKind::Missing,
                    "missing",
                ));
            }
        }
        for (key, child) in map {
            let Some(name) = key.as_str() else {
                out.push(KeyFinding::new(
                    &join(&item_path, &key_text(key)),
                    FindingKind::InvalidValue,
                    "keys must be strings",
                ));
                continue;
            };
            let field_path = join(&item_path, name);
            match name {
                "id" => match child.as_u64() {
                    Some(id) if id >= 1 => {
                        if !seen_ids.insert(id) {
                            out.push(KeyFinding::new(
                                &field_path,
                                FindingKind::InvalidValue,
                                format!("duplicate dependency bot id `{id}`"),
                            ));
                        }
                    }
                    _ => out.push(KeyFinding::new(
                        &field_path,
                        FindingKind::InvalidValue,
                        "expected a positive integer GitHub account id",
                    )),
                },
                "node_id" => check_bot_string_field(
                    child,
                    &field_path,
                    "node_id",
                    false,
                    &mut seen_nodes,
                    out,
                ),
                "login" => {
                    check_bot_string_field(child, &field_path, "login", true, &mut seen_logins, out)
                }
                _ => out.push(KeyFinding::new(
                    &field_path,
                    FindingKind::UnknownKey,
                    "unknown key",
                )),
            }
        }
    }
}

fn check_bot_string_field(
    value: &Value,
    path: &str,
    field: &str,
    case_insensitive_unique: bool,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<KeyFinding>,
) {
    let Some(text) = value.as_str() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            format!("expected a non-empty `{field}` string"),
        ));
        return;
    };
    if text.is_empty() || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            format!("`{field}` must be non-empty without whitespace or control characters"),
        ));
        return;
    }
    if contains_reference(text) {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "interpolation references (`${...}` or `{...}`) are not permitted in `github.contribution_bar`",
        ));
        return;
    }
    let key = if case_insensitive_unique {
        text.to_ascii_lowercase()
    } else {
        text.to_owned()
    };
    if !seen.insert(key) {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            format!("duplicate dependency bot {field} `{text}`"),
        ));
    }
}

/// Structural schema check for global-only `runner.contribution_hosts`.
pub(super) fn check_hosts(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of project slugs to stable computer IDs",
        ));
        return;
    };
    for (key, child) in map {
        let Some(slug) = key.as_str() else {
            out.push(KeyFinding::new(
                &join(path, &key_text(key)),
                FindingKind::InvalidValue,
                "project keys must be project slug strings",
            ));
            continue;
        };
        let child_path = join(path, slug);
        if let Err(error) = ProjectSlug::parse(slug) {
            out.push(KeyFinding::new(
                &child_path,
                FindingKind::InvalidValue,
                format!("invalid project slug `{slug}`: {error}"),
            ));
        }
        if child.as_str().and_then(MachineId::parse).is_none() {
            out.push(KeyFinding::new(
                &child_path,
                FindingKind::InvalidValue,
                "expected an existing stable machine ID",
            ));
        }
    }
}

/// Parses a validated `github.contribution_bar` YAML value into [`ContributionBar`].
pub(crate) fn parse_bar(value: &Value) -> Result<ContributionBar, ConfigError> {
    let mut findings = Vec::new();
    check_bar(value, CONTRIBUTION_BAR_KEY, &mut findings);
    if let Some(first) = findings.into_iter().next() {
        return Err(ConfigError::InvalidValue {
            key: first.key,
            message: first.message,
        });
    }
    let map = value
        .as_mapping()
        .ok_or_else(|| ConfigError::InvalidValue {
            key: CONTRIBUTION_BAR_KEY.into(),
            message: "expected a mapping".into(),
        })?;
    let max_changed_bytes = map
        .get("max_changed_bytes")
        .and_then(Value::as_u64)
        .filter(|&bytes| bytes >= 1)
        .ok_or_else(|| ConfigError::InvalidValue {
            key: format!("{CONTRIBUTION_BAR_KEY}.max_changed_bytes"),
            message: "expected a positive integer in bytes".into(),
        })?;
    let string_list = |field: &str| -> Result<Vec<String>, ConfigError> {
        map.get(field)
            .and_then(Value::as_sequence)
            .ok_or_else(|| ConfigError::InvalidValue {
                key: format!("{CONTRIBUTION_BAR_KEY}.{field}"),
                message: "expected a list of strings".into(),
            })?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| ConfigError::InvalidValue {
                        key: format!("{CONTRIBUTION_BAR_KEY}.{field}"),
                        message: "expected a string".into(),
                    })
            })
            .collect()
    };
    let required_headings = string_list("required_headings")?;
    let protected_paths = string_list("protected_paths")?
        .into_iter()
        .map(|raw| {
            ProtectedPath::parse(&raw).map_err(|refusal| ConfigError::InvalidValue {
                key: format!("{CONTRIBUTION_BAR_KEY}.protected_paths"),
                message: format!("protected path `{raw}` {refusal}"),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let judged_requirements = string_list("judged_requirements")?;
    let dependency_bots = map
        .get("dependency_bots")
        .and_then(Value::as_sequence)
        .ok_or_else(|| ConfigError::InvalidValue {
            key: format!("{CONTRIBUTION_BAR_KEY}.dependency_bots"),
            message: "expected a list of bot identities".into(),
        })?
        .iter()
        .map(|entry| {
            let id = entry
                .get("id")
                .and_then(Value::as_u64)
                .filter(|&id| id >= 1)
                .ok_or_else(|| ConfigError::InvalidValue {
                    key: format!("{CONTRIBUTION_BAR_KEY}.dependency_bots"),
                    message: "expected positive integer `id`".into(),
                })?;
            let node_id = entry
                .get("node_id")
                .and_then(Value::as_str)
                .ok_or_else(|| ConfigError::InvalidValue {
                    key: format!("{CONTRIBUTION_BAR_KEY}.dependency_bots"),
                    message: "expected string `node_id`".into(),
                })?
                .to_owned();
            let login = entry
                .get("login")
                .and_then(Value::as_str)
                .ok_or_else(|| ConfigError::InvalidValue {
                    key: format!("{CONTRIBUTION_BAR_KEY}.dependency_bots"),
                    message: "expected string `login`".into(),
                })?
                .to_owned();
            Ok(Bot { id, node_id, login })
        })
        .collect::<Result<Vec<_>, ConfigError>>()?;
    Ok(ContributionBar {
        max_changed_bytes,
        required_headings,
        protected_paths,
        judged_requirements,
        dependency_bots,
    })
}

/// Parses `runner.contribution_hosts` from a global or effective configuration.
pub(crate) fn parse_hosts(
    raw: Option<&Value>,
) -> Result<BTreeMap<ProjectSlug, MachineId>, ConfigError> {
    let Some(raw) = raw.filter(|value| !value.is_null()) else {
        return Ok(BTreeMap::new());
    };
    let mut findings = Vec::new();
    check_hosts(raw, CONTRIBUTION_HOSTS_KEY, &mut findings);
    if let Some(first) = findings.into_iter().next() {
        return Err(ConfigError::InvalidValue {
            key: first.key,
            message: first.message,
        });
    }
    let map = raw.as_mapping().ok_or_else(|| ConfigError::InvalidValue {
        key: CONTRIBUTION_HOSTS_KEY.into(),
        message: "expected a mapping of project slugs to stable computer IDs".into(),
    })?;
    let mut out = BTreeMap::new();
    for (key, value) in map {
        let slug = key
            .as_str()
            .and_then(|text| ProjectSlug::parse(text).ok())
            .ok_or_else(|| ConfigError::InvalidValue {
                key: CONTRIBUTION_HOSTS_KEY.into(),
                message: "invalid project slug".into(),
            })?;
        let machine =
            value
                .as_str()
                .and_then(MachineId::parse)
                .ok_or_else(|| ConfigError::InvalidValue {
                    key: join(CONTRIBUTION_HOSTS_KEY, slug.as_str()),
                    message: "expected an existing stable machine ID".into(),
                })?;
        out.insert(slug, machine);
    }
    Ok(out)
}

/// Resolves the designated serving computer for `project` from the machine's
/// global layer:
/// - With `ingress` configured, reuses `ingress.reactions` falling back to
///   `ingress.computer` (and rejects a conflicting `runner.contribution_hosts`
///   entry for the same project).
/// - Without `ingress` (sweep-only), requires an explicit valid
///   `runner.contribution_hosts.<project>` entry — never electing a sole host
///   implicitly.
pub(crate) fn resolve_serving_computer(
    global: Option<&Value>,
    project: &ProjectSlug,
) -> Result<MachineId, String> {
    let ingress = global
        .and_then(|g| g.get("ingress"))
        .filter(|v| !v.is_null());
    let explicit_host = global
        .and_then(|g| g.get("runner"))
        .and_then(|r| r.get("contribution_hosts"))
        .filter(|v| !v.is_null());

    if let Some(ingress) = ingress {
        let Some(host) = ingress
            .get("computer")
            .is_some()
            .then(|| reacting(Some(ingress)))
            .flatten()
        else {
            return Err(
                "`ingress` is declared without a valid `ingress.computer` / `ingress.reactions` machine ID; fix `ingress` in the global layer".to_owned(),
            );
        };
        if let Some(hosts_map) = explicit_host.and_then(Value::as_mapping)
            && let Some(entry) = hosts_map.get(project.as_str())
        {
            match entry.as_str().and_then(MachineId::parse) {
                Some(configured) if configured != host => {
                    return Err(format!(
                        "`ingress` designates `{host}` as the reacting computer for `{project}`, which conflicts with `{CONTRIBUTION_HOSTS_KEY}.{project}` (`{configured}`); remove the conflicting `{CONTRIBUTION_HOSTS_KEY}.{project}` entry or align it with `ingress`"
                    ));
                }
                None => {
                    return Err(format!(
                        "`{CONTRIBUTION_HOSTS_KEY}.{project}` is not a valid stable machine ID; remove it or set it to `{host}`"
                    ));
                }
                Some(_) => {}
            }
        }
        return Ok(host);
    }

    let Some(hosts) = explicit_host else {
        return Err(format!(
            "sweep-only outside contribution intake requires an explicit serving computer at `{CONTRIBUTION_HOSTS_KEY}.{project}` in the global layer (no implicit sole-host election); set `{CONTRIBUTION_HOSTS_KEY}.{project}` to this computer's stable machine ID (`instrukt config patch --global`), or configure `ingress`"
        ));
    };
    let Some(hosts_map) = hosts.as_mapping() else {
        return Err(format!(
            "`{CONTRIBUTION_HOSTS_KEY}` in the global layer is not a mapping; map `{project}` to a stable machine ID"
        ));
    };
    match hosts_map.get(project.as_str()) {
        None => Err(format!(
            "sweep-only outside contribution intake has no serving computer for `{project}`; set `{CONTRIBUTION_HOSTS_KEY}.{project}` in the global layer to the designated computer's stable machine ID"
        )),
        Some(raw) => raw.as_str().and_then(MachineId::parse).ok_or_else(|| {
            format!(
                "`{CONTRIBUTION_HOSTS_KEY}.{project}` in the global layer is not a valid stable machine ID; set it to an existing computer's stable machine ID"
            )
        }),
    }
}

/// All GitHub-verified webhook domains (`verify: github`) declared on a project
/// layer, sorted by domain name.
pub fn github_webhook_domains(project_value: &Value) -> Result<Vec<String>, ConfigError> {
    let sources = parse_webhooks(project_value.get("webhooks"))?;
    let mut domains = Vec::new();
    for (domain, source) in sources {
        if source.protocol()? == WebhookProtocol::Github {
            domains.push(domain);
        }
    }
    Ok(domains)
}

/// Whether a subscription `pattern` can match an event under webhook `domain`
/// (`<domain>.<event_name>`).
pub fn pattern_reaches_domain(pattern: &TypePattern, domain: &str) -> bool {
    let raw = pattern.as_str();
    raw == "*"
        || raw
            .strip_prefix(domain)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// Whether `event_type` belongs to any domain in `domains` (`<domain>.<rest>`).
pub fn event_type_in_domains(event_type: &str, domains: &[String]) -> bool {
    domains.iter().any(|domain| {
        event_type
            .strip_prefix(domain.as_str())
            .is_some_and(|rest| rest.starts_with('.'))
    })
}

/// Checks whether any active project-reaching subscription in `entries` (or any
/// dropped/unreadable entry) can deliver raw GitHub events from `github_domains`
/// to a session for `project`.
pub fn raw_route_readiness_for_entries(
    github_domains: &[String],
    project: Option<&ProjectSlug>,
    entries: &[IndexEntry],
    dropped: &[DroppedEntry],
) -> RawRouteReadiness {
    if github_domains.is_empty() {
        return RawRouteReadiness::Ready;
    }
    if project.is_none() {
        return RawRouteReadiness::Uncertain(
            "project slug is missing or invalid; cannot verify which published procedure subscriptions reach this project".to_owned(),
        );
    }
    if !dropped.is_empty() {
        let details = dropped
            .iter()
            .map(|entry| match &entry.id {
                Some(id) => format!("`{id}` ({})", entry.reason),
                None => entry.reason.clone(),
            })
            .collect::<Vec<_>>()
            .join("; ");
        return RawRouteReadiness::Uncertain(format!(
            "published subscription set has unreadable or dropped entries ({details}); repair the published procedures and run `instrukt sync`"
        ));
    }
    let mut conflicts = Vec::new();
    for entry in entries
        .iter()
        .filter(|entry| !entry.subscriptions.is_empty() && entry.delivered_by.is_empty())
    {
        if matches!(
            entry.subscription_home,
            Some(SubscriptionHome::Platform | SubscriptionHome::Company | SubscriptionHome::Person)
        ) {
            continue;
        }
        if entry.subscription_home == Some(SubscriptionHome::Project)
            && !entry_reaches_project(entry, project)
        {
            continue;
        }
        // Global or project-matching entry with `subscription_home: Project` or
        // missing `subscription_home`: evaluate via `subscriber_patterns` and
        // never drop errors via `.ok()`.
        if entry.subscription_home.is_none()
            && entry.scope == IndexScope::Local
            && Some(&entry.source_project) != project
        {
            continue;
        }
        let patterns = match subscriber_patterns(entry) {
            Ok(patterns) => patterns,
            Err(reason) => {
                return RawRouteReadiness::Uncertain(format!(
                    "published procedure `{}` has unreadable subscription rules ({reason}); repair its frontmatter and run `instrukt sync`",
                    entry.id
                ));
            }
        };
        for domain in github_domains {
            for pattern in &patterns {
                if pattern_reaches_domain(pattern, domain) {
                    conflicts.push(RawRouteConflict {
                        domain: domain.clone(),
                        procedure: entry.id.to_string(),
                        pattern: pattern.as_str().to_owned(),
                    });
                }
            }
        }
    }
    if conflicts.is_empty() {
        RawRouteReadiness::Ready
    } else {
        RawRouteReadiness::Conflict(conflicts)
    }
}

/// Checks raw-route readiness for `project_value` against the currently
/// published documentation index in `home`.
pub fn raw_route_readiness(
    home: &Home,
    project_value: &Value,
    project: Option<&ProjectSlug>,
) -> RawRouteReadiness {
    let domains = match github_webhook_domains(project_value) {
        Ok(domains) => domains,
        Err(error) => {
            return RawRouteReadiness::Uncertain(format!(
                "project `webhooks` declaration cannot be parsed ({error}); repair `webhooks` in `instrukt.yaml`"
            ));
        }
    };
    if domains.is_empty() {
        return RawRouteReadiness::Ready;
    }
    match GlobalIndex::load_entries(home) {
        Ok(Some(index)) => {
            raw_route_readiness_for_entries(&domains, project, &index.entries, &index.dropped)
        }
        Ok(None) => match PublishedRecord::load_all(home) {
            Ok(records) if records.is_empty() => RawRouteReadiness::Ready,
            Ok(_) => RawRouteReadiness::Uncertain(
                "published documentation index is absent while projects are published; repair publication with `instrukt sync`"
                    .to_owned(),
            ),
            Err(error) => RawRouteReadiness::Uncertain(format!(
                "published projects cannot be listed ({error}); repair publication state"
            )),
        },
        Err(error) => RawRouteReadiness::Uncertain(format!(
            "published documentation index cannot be read ({error}); repair publication with `instrukt sync`"
        )),
    }
}

/// Cross-key and environment findings for `github.contribution_bar` on a
/// project layer rooted at `root`. Empty when `github.contribution_bar` is absent.
pub(crate) fn findings(
    home: &Home,
    root: &Path,
    value: &Value,
    global: Option<&Value>,
) -> Result<Vec<KeyFinding>, ConfigError> {
    if !declared(value) {
        return Ok(Vec::new());
    }
    let finding = |message: String| {
        KeyFinding::new(
            CONTRIBUTION_BAR_KEY,
            FindingKind::ContributionIntakeNotReady,
            message,
        )
    };
    let mut found = Vec::new();
    if !todos_on(value, global)? {
        found.push(finding(
            "outside contribution intake requires `modules.todos: true` for this project; enable `modules.todos` or remove `github.contribution_bar`"
                .to_owned(),
        ));
    }
    let configured_repo = value
        .get("github")
        .and_then(|g| g.get("repository"))
        .and_then(Value::as_str);
    let api_url = global
        .and_then(|g| g.get("github"))
        .and_then(|g| g.get("api_url"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_GITHUB_API_URL);
    if let crate::github::CodeHost::Elsewhere { reason } =
        crate::github::resolve_code_host(configured_repo, api_url, root)?
    {
        found.push(finding(format!(
            "outside contribution intake requires a GitHub repository, and this project's code is not there: {reason}"
        )));
    }
    let project = value
        .get("project")
        .and_then(Value::as_str)
        .and_then(|slug| ProjectSlug::parse(slug).ok());
    match project.as_ref() {
        Some(slug) => {
            if let Err(reason) = resolve_serving_computer(global, slug) {
                found.push(finding(reason));
            }
        }
        None => {
            found.push(finding(
                "outside contribution intake requires a valid `project` slug in `instrukt.yaml`"
                    .to_owned(),
            ));
        }
    }
    match raw_route_readiness(home, value, project.as_ref()) {
        RawRouteReadiness::Ready => {}
        RawRouteReadiness::Uncertain(reason) => {
            found.push(finding(format!(
                "raw GitHub webhook route isolation cannot be verified: {reason}"
            )));
        }
        RawRouteReadiness::Conflict(conflicts) => {
            for conflict in conflicts {
                found.push(finding(format!(
                    "active procedure `{}` subscribes to `{}` which matches GitHub webhook domain `{}` and can deliver raw contribution material to a session; remove or narrow that subscription away from `{}` and run `instrukt sync`",
                    conflict.procedure, conflict.pattern, conflict.domain, conflict.domain
                )));
            }
        }
    }
    Ok(found)
}

/// Resolves the [`ContributionAdmission`] for one published project from its
/// already-validated findings, committed `project_value`, and `global_layer`.
pub(super) fn admit_project(
    root: &Path,
    project_slug: &ProjectSlug,
    project_value: Option<&Value>,
    global_layer: Option<&Value>,
    project_findings: &[Finding],
    todos_admitted: bool,
    todos_withheld_globally: bool,
) -> ContributionAdmission {
    let Some(value) = project_value.filter(|v| declared(v)) else {
        return ContributionAdmission::Absent;
    };
    let document = root.join(super::CONFIG_FILE_NAME);
    let mut withheld: Vec<Finding> = project_findings
        .iter()
        .filter(|finding| withholds_contributions(finding))
        .cloned()
        .collect();
    if !todos_admitted {
        let has_todos_reason = withheld.iter().any(|f| f.message.contains("modules.todos"));
        if !has_todos_reason {
            let detail = if todos_withheld_globally {
                "outside contribution intake requires admitted `modules.todos` and `llm.screening`; repair `llm.screening` in the global layer"
            } else {
                "outside contribution intake requires admitted `modules.todos`; resolve the `modules.todos` findings"
            };
            withheld.push(Finding {
                document: document.clone(),
                key: CONTRIBUTION_BAR_KEY.to_owned(),
                kind: FindingKind::ContributionIntakeNotReady,
                message: detail.to_owned(),
            });
        }
    }
    if !withheld.is_empty() {
        return ContributionAdmission::Withheld { findings: withheld };
    }
    let Some(raw_bar) = value
        .get("github")
        .and_then(|github| github.get("contribution_bar"))
    else {
        return ContributionAdmission::Absent;
    };
    let bar = match parse_bar(raw_bar) {
        Ok(bar) => bar,
        Err(error) => {
            return ContributionAdmission::Withheld {
                findings: vec![Finding {
                    document,
                    key: CONTRIBUTION_BAR_KEY.to_owned(),
                    kind: FindingKind::InvalidValue,
                    message: error.to_string(),
                }],
            };
        }
    };
    let serving_computer = match resolve_serving_computer(global_layer, project_slug) {
        Ok(host) => host,
        Err(reason) => {
            return ContributionAdmission::Withheld {
                findings: vec![Finding {
                    document,
                    key: CONTRIBUTION_BAR_KEY.to_owned(),
                    kind: FindingKind::ContributionIntakeNotReady,
                    message: reason,
                }],
            };
        }
    };
    let configured_repo = value
        .get("github")
        .and_then(|g| g.get("repository"))
        .and_then(Value::as_str);
    let api_url = global_layer
        .and_then(|g| g.get("github"))
        .and_then(|g| g.get("api_url"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_GITHUB_API_URL);
    let repository = match crate::github::resolve_code_host(configured_repo, api_url, root) {
        Ok(crate::github::CodeHost::GitHub { repository }) => repository,
        Ok(crate::github::CodeHost::Elsewhere { reason }) => {
            return ContributionAdmission::Withheld {
                findings: vec![Finding {
                    document,
                    key: CONTRIBUTION_BAR_KEY.to_owned(),
                    kind: FindingKind::ContributionIntakeNotReady,
                    message: format!(
                        "outside contribution intake requires a GitHub repository, and this project's code is not there: {reason}"
                    ),
                }],
            };
        }
        Err(error) => {
            return ContributionAdmission::Withheld {
                findings: vec![Finding {
                    document,
                    key: CONTRIBUTION_BAR_KEY.to_owned(),
                    kind: FindingKind::ContributionIntakeNotReady,
                    message: error.to_string(),
                }],
            };
        }
    };
    ContributionAdmission::Admitted {
        bar: Box::new(bar),
        serving_computer,
        repository,
    }
}

/// JSON Schema for project-only `github.contribution_bar` (no default on
/// `max_changed_bytes`).
pub(super) fn bar_json_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "description": "Committed outside contribution bar for this project (project layer only). All five fields are required; `max_changed_bytes` has no default. Absence leaves outside contribution intake off.",
        "required": [
            "max_changed_bytes",
            "required_headings",
            "protected_paths",
            "judged_requirements",
            "dependency_bots"
        ],
        "additionalProperties": false,
        "properties": {
            "max_changed_bytes": {
                "type": "integer",
                "minimum": 1,
                "description": "Positive changed-byte allowance in bytes for one outside contribution diff. Has no default; the project declares it explicitly."
            },
            "required_headings": {
                "type": "array",
                "description": "Exact single-line Markdown heading titles required in every outside pull request description.",
                "items": {
                    "type": "string",
                    "pattern": "^\\S([^\\n\\r]*\\S)?$"
                }
            },
            "protected_paths": {
                "type": "array",
                "description": "Repository-relative file paths or directory prefixes ending in `/` that outside contributions may not modify.",
                "items": {
                    "type": "string",
                    "pattern": "^(?!/)(?!.*\\\\)(?!.*//)(?!\\.git(?:/|$))[^\\u0000-\\u001F\\u007F]+$"
                }
            },
            "judged_requirements": {
                "type": "array",
                "description": "Project-specific requirements evaluated by the capability-free assessment once the mechanical bar passes.",
                "items": {
                    "type": "string",
                    "pattern": "\\S"
                }
            },
            "dependency_bots": {
                "type": "array",
                "description": "Stable GitHub bot account identities (`{id, node_id, login}`) of dependency automation used by this project.",
                "items": {
                    "type": "object",
                    "required": ["id", "node_id", "login"],
                    "additionalProperties": false,
                    "properties": {
                        "id": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "Stable numeric GitHub account ID."
                        },
                        "node_id": {
                            "type": "string",
                            "pattern": "^\\S+$",
                            "description": "Stable GitHub GraphQL node ID."
                        },
                        "login": {
                            "type": "string",
                            "pattern": "^\\S+$",
                            "description": "GitHub bot login (for example `renovate[bot]`)."
                        }
                    }
                }
            }
        }
    })
}

/// JSON Schema for global-only `runner.contribution_hosts`.
pub(super) fn hosts_json_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "description": "Mapping from project slug to the stable machine ID of the serving computer for sweep-only outside contribution intake (global layer only; no implicit sole-host election).",
        "propertyNames": {
            "type": "string",
            "pattern": "^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$"
        },
        "additionalProperties": {
            "type": "string",
            "pattern": "^[0-9a-f]{16,64}$"
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    fn valid_bar_yaml() -> &'static str {
        "\
max_changed_bytes: 8192
required_headings:
  - Problem
  - Change
  - Checks
protected_paths:
  - .github/
  - instrukt.yaml
judged_requirements:
  - Focuses on one well-scoped change
dependency_bots:
  - id: 29139614
    node_id: MDM6Qm90MjkxMzk2MTQ=
    login: renovate[bot]
"
    }

    fn entry(
        id: &str,
        scope: &str,
        source_project: &str,
        home: Option<&str>,
        subs: &[&str],
    ) -> IndexEntry {
        let mut obj = serde_json::json!({
            "id": id,
            "description": "d",
            "type": "procedure",
            "scope": scope,
            "domain": "sdlc",
            "path": format!("{id}.md"),
            "source_project": source_project,
            "role": "watcher",
            "subscriptions": subs,
        });
        if let Some(home) = home {
            obj["subscription_home"] = serde_json::json!(home);
        }
        serde_json::from_value(obj).unwrap()
    }

    #[test]
    fn valid_bar_parses_and_protected_paths_match_files_and_prefixes() {
        let bar = parse_bar(&yaml(valid_bar_yaml())).unwrap();
        assert_eq!(bar.max_changed_bytes, 8192);
        assert_eq!(bar.required_headings, vec!["Problem", "Change", "Checks"]);
        assert_eq!(bar.dependency_bots.len(), 1);
        assert!(bar.protected_paths[0].is_dir_prefix());
        assert!(bar.protected_paths[0].matches(".github/workflows/ci.yml"));
        assert!(!bar.protected_paths[0].matches(".github-other/a.yml"));
        assert!(!bar.protected_paths[1].is_dir_prefix());
        assert!(bar.protected_paths[1].matches("instrukt.yaml"));
        assert!(!bar.protected_paths[1].matches("instrukt.yaml.bak"));
    }

    #[test]
    fn incomplete_bar_or_zero_limit_or_interpolation_is_refused() {
        let missing = yaml(
            "required_headings: []\nprotected_paths: []\njudged_requirements: []\ndependency_bots: []\n",
        );
        let mut out = Vec::new();
        check_bar(&missing, CONTRIBUTION_BAR_KEY, &mut out);
        assert!(
            out.iter()
                .any(|f| f.key == "github.contribution_bar.max_changed_bytes"
                    && f.kind == FindingKind::Missing)
        );

        let zero = yaml(
            "max_changed_bytes: 0\nrequired_headings: []\nprotected_paths: []\njudged_requirements: []\ndependency_bots: []\n",
        );
        let mut out = Vec::new();
        check_bar(&zero, CONTRIBUTION_BAR_KEY, &mut out);
        assert!(
            out.iter()
                .any(|f| f.key == "github.contribution_bar.max_changed_bytes"
                    && f.kind == FindingKind::InvalidValue)
        );

        let interp = yaml(
            "max_changed_bytes: 100\nrequired_headings: ['${SECRET}']\nprotected_paths: ['{project}/a']\njudged_requirements: ['use ${TOK}']\ndependency_bots: [{id: 1, node_id: '${N}', login: 'b[bot]'}]\n",
        );
        let mut out = Vec::new();
        check_bar(&interp, CONTRIBUTION_BAR_KEY, &mut out);
        assert_eq!(out.len(), 4, "{out:?}");
    }

    #[test]
    fn unsafe_protected_paths_are_rejected() {
        for bad in [
            "",
            "/",
            "/etc/passwd",
            "../a",
            "a/../b",
            "./a",
            "a//b",
            "a\\b",
            ".git/config",
            ".GIT/HEAD",
            "a\nb",
        ] {
            assert!(
                ProtectedPath::parse(bad).is_err(),
                "expected refusal for {bad:?}"
            );
        }
        assert_eq!(
            ProtectedPath::parse("src/lib.rs"),
            Ok(ProtectedPath::File("src/lib.rs".into()))
        );
        assert_eq!(
            ProtectedPath::parse(".github/"),
            Ok(ProtectedPath::DirPrefix(".github/".into()))
        );
    }

    #[test]
    fn serving_computer_requires_explicit_host_without_ingress_and_reuses_reacting_with_ingress() {
        let project = ProjectSlug::parse("demo").unwrap();
        let host_a = MachineId::parse("0123456789abcdef").unwrap();
        let host_b = MachineId::parse("fedcba9876543210").unwrap();

        // Sweep-only without runner.contribution_hosts fails (no implicit election).
        let bare = yaml("schema_version: 17\n");
        assert!(resolve_serving_computer(Some(&bare), &project).is_err());

        // Sweep-only with explicit runner.contribution_hosts succeeds.
        let sweep = yaml(&format!(
            "schema_version: 17\nrunner:\n  contribution_hosts:\n    demo: {host_a}\n"
        ));
        assert_eq!(
            resolve_serving_computer(Some(&sweep), &project),
            Ok(host_a.clone())
        );

        // Ingress with computer only falls back to ingress.computer.
        let ingress_only = yaml(&format!(
            "schema_version: 17\ningress:\n  computer: {host_a}\n  port: 8787\n"
        ));
        assert_eq!(
            resolve_serving_computer(Some(&ingress_only), &project),
            Ok(host_a.clone())
        );

        // Ingress with reactions uses ingress.reactions.
        let ingress_react = yaml(&format!(
            "schema_version: 17\ningress:\n  computer: {host_a}\n  reactions: {host_b}\n  port: 8787\n"
        ));
        assert_eq!(
            resolve_serving_computer(Some(&ingress_react), &project),
            Ok(host_b.clone())
        );

        // Conflicting runner.contribution_hosts beside ingress fails.
        let conflict = yaml(&format!(
            "schema_version: 17\ningress:\n  computer: {host_a}\n  port: 8787\nrunner:\n  contribution_hosts:\n    demo: {host_b}\n"
        ));
        assert!(resolve_serving_computer(Some(&conflict), &project).is_err());
    }

    #[test]
    fn raw_route_readiness_detects_custom_domain_wildcards_local_and_uncertainty() {
        let demo = ProjectSlug::parse("demo").unwrap();
        let domains = vec!["gh_upstream".to_owned()];

        // Unrelated subscription is ready.
        let safe = [entry(
            "sdlc/procedure/review",
            "global",
            "instrukt",
            Some("project"),
            &["runner.review_needed"],
        )];
        assert_eq!(
            raw_route_readiness_for_entries(&domains, Some(&demo), &safe, &[]),
            RawRouteReadiness::Ready
        );

        // Local subscription in another project does not reach demo.
        let other = [entry(
            "project/other/procedure/gh",
            "local",
            "other",
            Some("project"),
            &["gh_upstream.*"],
        )];
        assert_eq!(
            raw_route_readiness_for_entries(&domains, Some(&demo), &other, &[]),
            RawRouteReadiness::Ready
        );

        // Global wildcard `*` conflicts.
        let wild = [entry(
            "sdlc/procedure/all",
            "global",
            "instrukt",
            Some("project"),
            &["*"],
        )];
        assert!(matches!(
            raw_route_readiness_for_entries(&domains, Some(&demo), &wild, &[]),
            RawRouteReadiness::Conflict(ref c) if c.len() == 1 && c[0].domain == "gh_upstream" && c[0].pattern == "*"
        ));

        // Exact event on custom GitHub-verified domain conflicts.
        let exact = [entry(
            "project/demo/procedure/pr",
            "local",
            "demo",
            Some("project"),
            &["gh_upstream.pull_request"],
        )];
        assert!(matches!(
            raw_route_readiness_for_entries(&domains, Some(&demo), &exact, &[]),
            RawRouteReadiness::Conflict(ref c) if c.len() == 1 && c[0].pattern == "gh_upstream.pull_request"
        ));

        // Unparseable subscription pattern returns Uncertain rather than dropping via `.ok()`.
        let bad_pattern = [entry(
            "sdlc/procedure/bad",
            "global",
            "instrukt",
            Some("project"),
            &["gh_upstream.pr*"],
        )];
        assert!(matches!(
            raw_route_readiness_for_entries(&domains, Some(&demo), &bad_pattern, &[]),
            RawRouteReadiness::Uncertain(_)
        ));

        // Dropped index entry returns Uncertain.
        let dropped = [DroppedEntry {
            id: Some("sdlc/procedure/broken".into()),
            reason: "bad yaml".into(),
        }];
        assert!(matches!(
            raw_route_readiness_for_entries(&domains, Some(&demo), &safe, &dropped),
            RawRouteReadiness::Uncertain(_)
        ));
    }
}
