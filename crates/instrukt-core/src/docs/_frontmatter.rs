//! Authored frontmatter: the typed fields every consumer reads, and the
//! checks that decide where each field is allowed.

use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};

use super::_finding::FindingCode;
use super::_identity::Taxonomy;
use crate::cron::CatchUp;
use crate::ids::{ProjectSlug, TodoSlug};
use crate::subscription::{SubscriptionAttendance, SubscriptionHome, SubscriptionIdentity};

/// `visibility`: audience classification enforced across validation,
/// standalone skill publication, and retrieval (`local` < `internal` < `public`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Local,
    #[default]
    Internal,
    Public,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Internal => "internal",
            Self::Public => "public",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "local" => Some(Self::Local),
            "internal" => Some(Self::Internal),
            "public" => Some(Self::Public),
            _ => None,
        }
    }
}

/// One launch argument a procedure declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Parameter {
    pub name: String,
    pub required: bool,
    pub rest: bool,
}

/// Documentation subcommand permitted through the guest command proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JailDocsOp {
    Index,
    Get,
}

impl JailDocsOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::Get => "get",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "index" => Some(Self::Index),
            "get" => Some(Self::Get),
            _ => None,
        }
    }
}

/// One typed tool allowlist entry declared inside a procedure's `jail.tools`.
/// Closed enum: no raw command strings, wildcards, or regexes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum JailTool {
    /// `instrukt docs index` or `instrukt docs get` under `ReadAccess::PublicOnly`.
    #[serde(rename = "docs")]
    Docs(JailDocsOp),
    /// Exact `(server, tool)` `instrukt mcp call` grant under bound customer identity.
    #[serde(rename = "mcp")]
    Mcp { server: ProjectSlug, tool: String },
    /// Named trusted guest CLI tool defined in `company.yaml` under `jailed_runtime.cli_tools`.
    #[serde(rename = "cli")]
    Cli(ProjectSlug),
}

/// Procedure front-matter `jail:` declaration selecting isolated container execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JailSpec {
    pub tools: Vec<JailTool>,
}

/// What a procedure declares about how a session is started into it. Empty
/// for every other snippet. Fields hold only well-formed values; a
/// malformed one is absent here and reported by validation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct ProcedureEntry {
    pub role: Option<String>,
    pub activation_trigger: Option<String>,
    pub subscriptions: Vec<String>,
    pub subscription_home: Option<SubscriptionHome>,
    pub subscription_identity: SubscriptionIdentity,
    pub subscription_attendance: SubscriptionAttendance,
    pub parameters: Vec<Parameter>,
    pub interruptible: bool,
    pub default_schedule: Option<String>,
    pub default_catch_up: Option<CatchUp>,
    pub default_subscriptions: Vec<String>,
    pub jail: Option<JailSpec>,
}

impl ProcedureEntry {
    /// Whether the procedure carries root frontmatter (`role`,
    /// `subscriptions`, `activation_trigger`): a session is
    /// started into it.
    pub fn is_root(&self) -> bool {
        self.role.is_some() || !self.subscriptions.is_empty() || self.activation_trigger.is_some()
    }
}

/// A snippet's authored frontmatter, read leniently: a field that is
/// malformed reads as absent.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frontmatter {
    pub description: Option<String>,
    pub visibility: Visibility,
    pub eval: bool,
    /// Non-empty when the snippet is pending.
    pub delivered_by: Vec<TodoSlug>,
    pub entry: ProcedureEntry,
    /// The whole mapping as authored.
    pub raw: Mapping,
}

const PROCEDURE_FIELDS: [&str; 12] = [
    "activation_trigger",
    "subscriptions",
    "subscription_home",
    "subscription_identity",
    "subscription_attendance",
    "role",
    "parameters",
    "interruptible",
    "default_schedule",
    "default_catch_up",
    "default_subscriptions",
    "jail",
];
const CLASSIFICATION_FIELDS: [&str; 4] = ["id", "type", "scope", "domain"];

/// The YAML of a frontmatter block as a mapping; `None` when it is not one.
/// An empty block is an empty mapping.
pub(crate) fn parse_mapping(yaml: Option<&str>) -> Option<Mapping> {
    let Some(yaml) = yaml else {
        return Some(Mapping::new());
    };
    match serde_yaml_ng::from_str::<Value>(yaml) {
        Ok(Value::Mapping(map)) => Some(map),
        Ok(Value::Null) => Some(Mapping::new()),
        _ => None,
    }
}

fn get<'a>(map: &'a Mapping, key: &str) -> Option<&'a Value> {
    map.get(key)
}

fn non_empty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl Frontmatter {
    /// Reads the typed fields of `raw`. Procedure fields are read only for
    /// a procedure.
    pub(super) fn read(raw: Mapping, taxonomy: Option<Taxonomy>) -> Self {
        let description = non_empty_str(get(&raw, "description"));
        let visibility = get(&raw, "visibility")
            .and_then(Value::as_str)
            .and_then(Visibility::parse)
            .unwrap_or_default();
        let eval = get(&raw, "eval").and_then(Value::as_bool).unwrap_or(false);
        let delivered_by = get(&raw, "delivered_by")
            .and_then(Value::as_sequence)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().and_then(|s| TodoSlug::parse(s).ok()))
                    .collect()
            })
            .unwrap_or_default();
        let entry = if taxonomy == Some(Taxonomy::Procedure) {
            read_entry(&raw)
        } else {
            ProcedureEntry::default()
        };
        Self {
            description,
            visibility,
            eval,
            delivered_by,
            entry,
            raw,
        }
    }
}

fn read_entry(raw: &Mapping) -> ProcedureEntry {
    let role = non_empty_str(get(raw, "role"));
    let activation_trigger = non_empty_str(get(raw, "activation_trigger"));
    let subscriptions = match get(raw, "subscriptions").and_then(Value::as_sequence) {
        Some(items)
            if items
                .iter()
                .all(|v| v.as_str().is_some_and(is_type_pattern)) =>
        {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        }
        _ => Vec::new(),
    };
    let role = role.or_else(|| (!subscriptions.is_empty()).then(|| "event-handler".into()));
    let parameters = get(raw, "parameters")
        .filter(|_| role.is_some())
        .and_then(|v| parse_parameters(v).ok())
        .unwrap_or_default();
    let interruptible = get(raw, "interruptible")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let default_schedule = get(raw, "default_schedule")
        .and_then(Value::as_str)
        .and_then(|raw| crate::cron::normalize_cron_expr(raw).ok());
    let default_catch_up = default_schedule.as_ref().and_then(|_| {
        get(raw, "default_catch_up")
            .and_then(Value::as_str)
            .and_then(CatchUp::parse)
    });
    let default_subscriptions = match get(raw, "default_subscriptions").and_then(Value::as_sequence)
    {
        Some(items)
            if !items.is_empty()
                && items
                    .iter()
                    .all(|v| v.as_str().is_some_and(is_type_pattern)) =>
        {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        }
        _ => Vec::new(),
    };
    let jail = get(raw, "jail").and_then(|v| parse_jail(v).ok());
    ProcedureEntry {
        role,
        activation_trigger,
        subscriptions,
        subscription_home: get(raw, "subscription_home")
            .and_then(|v| serde_yaml_ng::from_value(v.clone()).ok()),
        subscription_identity: get(raw, "subscription_identity")
            .and_then(|v| serde_yaml_ng::from_value(v.clone()).ok())
            .unwrap_or_default(),
        subscription_attendance: get(raw, "subscription_attendance")
            .and_then(|v| serde_yaml_ng::from_value(v.clone()).ok())
            .unwrap_or_default(),
        parameters,
        interruptible,
        default_schedule,
        default_catch_up,
        default_subscriptions,
        jail,
    }
}

/// Validates and parses a procedure's `jail` front-matter mapping.
pub(crate) fn parse_jail(value: &Value) -> Result<JailSpec, String> {
    let map = value
        .as_mapping()
        .ok_or_else(|| "jail must be a mapping with a non-empty `tools` list".to_owned())?;
    if let Some(key) = map.keys().find(|k| k.as_str() != Some("tools")) {
        return Err(format!("unknown key `{}` in jail", yaml_text(key)));
    }
    let items = map
        .get("tools")
        .and_then(Value::as_sequence)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| "jail.tools must be a non-empty list".to_owned())?;
    let mut tools = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let entry = item
            .as_mapping()
            .filter(|m| m.len() == 1)
            .ok_or_else(|| format!("jail.tools[{index}] must be a single-key tool entry"))?;
        let Some((key, val)) = entry.iter().next() else {
            return Err(format!(
                "jail.tools[{index}] must be a single-key tool entry"
            ));
        };
        let tool = match key.as_str() {
            Some("docs") => {
                let raw_op = val
                    .as_str()
                    .ok_or_else(|| format!("jail.tools[{index}].docs must be `index` or `get`"))?;
                let op = JailDocsOp::parse(raw_op).ok_or_else(|| {
                    format!(
                        "jail.tools[{index}].docs `{raw_op}` is invalid; expected `index` or `get`"
                    )
                })?;
                JailTool::Docs(op)
            }
            Some("mcp") => {
                let mcp_map = val.as_mapping().ok_or_else(|| {
                    format!("jail.tools[{index}].mcp must be a mapping of `server` and `tool`")
                })?;
                if let Some(extra) = mcp_map
                    .keys()
                    .find(|k| !matches!(k.as_str(), Some("server" | "tool")))
                {
                    return Err(format!(
                        "jail.tools[{index}].mcp has unknown key `{}`",
                        yaml_text(extra)
                    ));
                }
                let server_raw = non_empty_str(mcp_map.get("server")).ok_or_else(|| {
                    format!("jail.tools[{index}].mcp.server must be a non-empty server slug")
                })?;
                let server = ProjectSlug::parse(&server_raw).map_err(|_| {
                    format!("jail.tools[{index}].mcp.server `{server_raw}` is not a valid slug")
                })?;
                let tool = non_empty_str(mcp_map.get("tool")).ok_or_else(|| {
                    format!("jail.tools[{index}].mcp.tool must be a non-empty tool name")
                })?;
                if tool
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c == '*')
                {
                    return Err(format!(
                        "jail.tools[{index}].mcp.tool `{tool}` must be an exact tool name without whitespace or wildcards"
                    ));
                }
                JailTool::Mcp { server, tool }
            }
            Some("cli") => {
                let cli_raw = non_empty_str(Some(val)).ok_or_else(|| {
                    format!("jail.tools[{index}].cli must be a non-empty tool slug")
                })?;
                let cli = ProjectSlug::parse(&cli_raw).map_err(|_| {
                    format!("jail.tools[{index}].cli `{cli_raw}` is not a valid tool slug")
                })?;
                JailTool::Cli(cli)
            }
            _ => {
                return Err(format!(
                    "jail.tools[{index}] has unsupported kind `{}`; expected `docs`, `mcp`, or `cli`",
                    yaml_text(key)
                ));
            }
        };
        if tools.contains(&tool) {
            return Err(format!("jail.tools[{index}] duplicates an earlier entry"));
        }
        tools.push(tool);
    }
    Ok(JailSpec { tools })
}

/// An event type pattern: an exact dotted name, a whole-segment prefix
/// followed by `.*`, or `*`.
pub(super) fn is_type_pattern(pattern: &str) -> bool {
    crate::event_type::TypePattern::parse(pattern).is_ok()
}

fn parse_parameters(value: &Value) -> Result<Vec<Parameter>, String> {
    let items = value.as_sequence().ok_or_else(|| "not a list".to_owned())?;
    let mut out: Vec<Parameter> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let map = item
            .as_mapping()
            .ok_or_else(|| format!("entry {index} is not a mapping"))?;
        if let Some(key) = map
            .keys()
            .find(|k| !matches!(k.as_str(), Some("name" | "required" | "rest")))
        {
            return Err(format!("entry {index} has key {}", yaml_text(key)));
        }
        let name =
            non_empty_str(map.get("name")).ok_or_else(|| format!("entry {index} has no name"))?;
        let flag = |key: &str| match map.get(key) {
            None => Ok(false),
            Some(v) => v
                .as_bool()
                .ok_or_else(|| format!("entry {index} `{key}` is not a boolean")),
        };
        let required = flag("required")?;
        let rest = flag("rest")?;
        if out.iter().any(|p| p.name == name) {
            return Err(format!("duplicate name {name}"));
        }
        out.push(Parameter {
            name,
            required,
            rest,
        });
    }
    if let Some(position) = out.iter().position(|p| p.rest)
        && position + 1 != out.len()
    {
        return Err(format!("rest entry {} is not last", out[position].name));
    }
    Ok(out)
}

fn yaml_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => serde_yaml_ng::to_string(other)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default(),
    }
}

/// One frontmatter finding: its code and offending value.
pub(super) type Issue = (FindingCode, Option<String>);

/// The frontmatter findings of a snippet of `taxonomy` (`None` when the
/// path yields no taxonomy) whose file name stem is `stem`. `yaml` is the
/// frontmatter as written, which `raw` was parsed from.
pub(super) fn check(
    raw: &Mapping,
    yaml: Option<&str>,
    taxonomy: Option<Taxonomy>,
    stem: &str,
) -> Vec<Issue> {
    let mut issues = Vec::new();
    let authored: Vec<&str> = CLASSIFICATION_FIELDS
        .into_iter()
        .filter(|key| raw.contains_key(*key))
        .collect();
    if !authored.is_empty() {
        issues.push((
            FindingCode::ClassificationAuthored,
            Some(authored.join(", ")),
        ));
    }
    if non_empty_str(get(raw, "description")).is_none() {
        issues.push((FindingCode::DescriptionMissing, None));
    }
    if let Some(value) = get(raw, "visibility")
        && value.as_str().and_then(Visibility::parse).is_none()
    {
        issues.push((FindingCode::VisibilityInvalid, Some(yaml_text(value))));
    }
    if let Some(value) = get(raw, "eval")
        && !value.is_bool()
    {
        issues.push((FindingCode::EvalInvalid, Some(yaml_text(value))));
    }
    check_delivered_by(raw, &mut issues);
    if let Some(value) = get(raw, "binding_reservations")
        && (taxonomy != Some(Taxonomy::Spec)
            || !value.as_mapping().is_some_and(|map| {
                map.iter().all(|(id, slug)| {
                    id.as_str()
                        .and_then(|id| crate::ids::UseCaseId::parse(id).ok())
                        .is_some()
                        && slug
                            .as_str()
                            .and_then(|slug| TodoSlug::parse(slug).ok())
                            .is_some()
                })
            }))
    {
        issues.push((
            FindingCode::BindingReservationsInvalid,
            Some(yaml_text(value)),
        ));
    }
    match taxonomy {
        Some(Taxonomy::Procedure) => check_procedure(raw, &mut issues),
        Some(_) => {
            for field in PROCEDURE_FIELDS {
                if raw.contains_key(field) {
                    issues.push((FindingCode::ProcedureFieldMisplaced, Some(field.to_owned())));
                }
            }
        }
        None => {}
    }
    if taxonomy == Some(Taxonomy::Adr) {
        check_adr(raw, yaml, stem, &mut issues);
    }
    issues
}

fn check_delivered_by(raw: &Mapping, issues: &mut Vec<Issue>) {
    let Some(value) = get(raw, "delivered_by") else {
        return;
    };
    let items = match value.as_sequence() {
        Some(items) if !items.is_empty() && items.iter().all(Value::is_string) => items,
        _ => {
            issues.push((FindingCode::DeliveredByInvalid, Some(yaml_text(value))));
            return;
        }
    };
    for slug in items.iter().filter_map(Value::as_str) {
        if TodoSlug::parse(slug).is_err() {
            issues.push((FindingCode::PendingSlugInvalid, Some(slug.to_owned())));
        }
    }
}

fn check_procedure(raw: &Mapping, issues: &mut Vec<Issue>) {
    let trigger = get(raw, "activation_trigger");
    let subscriptions = get(raw, "subscriptions");
    if let Some(value) = trigger
        && non_empty_str(Some(value)).is_none()
    {
        issues.push((
            FindingCode::ActivationTriggerInvalid,
            Some(yaml_text(value)),
        ));
    }
    if let Some(value) = subscriptions {
        match value.as_sequence() {
            Some(items) if !items.is_empty() => {
                for item in items {
                    if !item.as_str().is_some_and(is_type_pattern) {
                        issues.push((FindingCode::SubscriptionsInvalid, Some(yaml_text(item))));
                    }
                }
            }
            _ => issues.push((FindingCode::SubscriptionsInvalid, Some(yaml_text(value)))),
        }
    }
    if trigger.is_some() && subscriptions.is_some() {
        issues.push((FindingCode::ActivationConflict, None));
    }
    let role = get(raw, "role");
    if let Some(value) = role
        && non_empty_str(Some(value)).is_none()
    {
        issues.push((FindingCode::RoleInvalid, Some(yaml_text(value))));
    }
    if subscriptions.is_some() && !raw.contains_key("subscription_home") {
        issues.push((
            FindingCode::SubscriptionHomeMissing,
            Some("subscription_home".into()),
        ));
    }
    for field in [
        "subscription_home",
        "subscription_identity",
        "subscription_attendance",
        "interruptible",
    ] {
        let Some(value) = get(raw, field) else {
            continue;
        };
        if subscriptions.is_none() {
            issues.push((
                FindingCode::DeliverySettingMisplaced,
                Some(field.to_owned()),
            ));
            continue;
        }
        let valid = match field {
            "subscription_home" => matches!(
                value.as_str(),
                Some("project" | "platform" | "company" | "person")
            ),
            "subscription_identity" => matches!(value.as_str(), Some("home" | "subject")),
            "subscription_attendance" => matches!(value.as_str(), Some("attended" | "unattended")),
            _ => value.is_bool(),
        };
        if !valid {
            issues.push((
                FindingCode::DeliverySettingInvalid,
                Some(format!("{field}: {}", yaml_text(value))),
            ));
        }
    }
    if let Some(value) = get(raw, "parameters") {
        if read_entry(raw).role.is_none() {
            issues.push((FindingCode::ParametersWithoutRole, None));
        } else if let Err(why) = parse_parameters(value) {
            issues.push((FindingCode::ParametersInvalid, Some(why)));
        }
    }
    let default_schedule = get(raw, "default_schedule");
    if let Some(value) = default_schedule
        && !value
            .as_str()
            .is_some_and(|expr| crate::cron::normalize_cron_expr(expr).is_ok())
    {
        issues.push((FindingCode::DefaultScheduleInvalid, Some(yaml_text(value))));
    }
    if let Some(value) = get(raw, "default_catch_up") {
        if default_schedule.is_none() {
            issues.push((
                FindingCode::DefaultScheduleMisplaced,
                Some("default_catch_up".into()),
            ));
        } else if !value
            .as_str()
            .is_some_and(|raw| CatchUp::parse(raw).is_some())
        {
            issues.push((FindingCode::DefaultCatchUpInvalid, Some(yaml_text(value))));
        }
    }
    if let Some(value) = get(raw, "default_subscriptions") {
        match value.as_sequence() {
            Some(items) if !items.is_empty() => {
                for item in items {
                    if !item.as_str().is_some_and(is_type_pattern) {
                        issues.push((
                            FindingCode::DefaultSubscriptionsInvalid,
                            Some(yaml_text(item)),
                        ));
                    }
                }
            }
            _ => issues.push((
                FindingCode::DefaultSubscriptionsInvalid,
                Some(yaml_text(value)),
            )),
        }
    }
    if let Some(value) = get(raw, "jail")
        && let Err(why) = parse_jail(value)
    {
        issues.push((FindingCode::JailInvalid, Some(why)));
    }
}

fn check_adr(raw: &Mapping, yaml: Option<&str>, stem: &str, issues: &mut Vec<Issue>) {
    let date = get(raw, "date");
    if !date.and_then(Value::as_str).is_some_and(is_iso_date) {
        issues.push((FindingCode::AdrDateInvalid, date.map(yaml_text)));
    }
    let number = get(raw, "number");
    let prefix: String = stem.chars().take_while(char::is_ascii_digit).collect();
    let matches_prefix =
        adr_number(number, yaml).is_some_and(|n| prefix.parse::<u64>().is_ok_and(|p| p == n));
    if !matches_prefix {
        issues.push((FindingCode::AdrNumberInvalid, number.map(yaml_text)));
    }
}

/// An `adr`'s `number`: an unquoted integer. Written with leading zeros
/// (`0049`, as its file name prefix is) it is read as that decimal integer,
/// never as YAML 1.1 octal; a quoted value is a string, not a number.
fn adr_number(number: Option<&Value>, yaml: Option<&str>) -> Option<u64> {
    let written = yaml.and_then(|yaml| top_level_value(yaml, "number"));
    match written {
        Some(text) if !text.is_empty() && text.chars().all(|c| c.is_ascii_digit()) => {
            text.parse().ok()
        }
        Some(text) if text.starts_with(['\'', '"']) => None,
        _ => number.and_then(Value::as_u64),
    }
}

/// The value text of a top-level `key:` line of `yaml`, as written, without
/// a trailing comment.
fn top_level_value<'y>(yaml: &'y str, key: &str) -> Option<&'y str> {
    yaml.lines().find_map(|line| {
        let rest = line.strip_prefix(key)?.trim_start_matches([' ', '\t']);
        let value = rest.strip_prefix(':')?;
        let value = match value.find(" #") {
            Some(at) => &value[..at],
            None => value,
        };
        Some(value.trim())
    })
}

fn is_iso_date(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    matches!(parts[..], [y, m, d]
        if y.len() == 4 && m.len() == 2 && d.len() == 2
            && [y, m, d].iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))
            && (1..=12).contains(&m.parse::<u8>().unwrap_or(0))
            && (1..=31).contains(&d.parse::<u8>().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(yaml: &str) -> Mapping {
        parse_mapping(Some(yaml)).unwrap()
    }

    fn codes(yaml: &str, taxonomy: Taxonomy) -> Vec<FindingCode> {
        check(&map(yaml), Some(yaml), Some(taxonomy), "x")
            .into_iter()
            .map(|(code, _)| code)
            .collect()
    }

    #[test]
    fn a_minimal_snippet_passes() {
        assert!(
            codes(
                "description: d\nvisibility: public\neval: true\n",
                Taxonomy::Policy
            )
            .is_empty()
        );
    }

    #[test]
    fn misplaced_and_malformed_fields_are_findings() {
        assert_eq!(
            codes("description: d\nrole: x\nid: a/b\n", Taxonomy::Concept),
            [
                FindingCode::ClassificationAuthored,
                FindingCode::ProcedureFieldMisplaced
            ]
        );
        assert_eq!(
            codes("visibility: secret\neval: yes please\n", Taxonomy::Policy),
            [
                FindingCode::DescriptionMissing,
                FindingCode::VisibilityInvalid,
                FindingCode::EvalInvalid
            ]
        );
    }

    #[test]
    fn procedure_entry_rules_hold() {
        let found = codes(
            "description: d\nactivation_trigger: t\nsubscriptions: ['a.b.*', 'a*b']\n\
             parameters: []\ninterruptible: 3\n",
            Taxonomy::Procedure,
        );
        assert_eq!(
            found,
            [
                FindingCode::SubscriptionsInvalid,
                FindingCode::ActivationConflict,
                FindingCode::SubscriptionHomeMissing,
                FindingCode::DeliverySettingInvalid,
                FindingCode::ParametersWithoutRole,
            ]
        );
    }

    #[test]
    fn subscriptions_require_an_explicit_home_kind() {
        assert_eq!(
            codes(
                "description: d\nrole: responder\nsubscriptions: ['*']\n",
                Taxonomy::Procedure
            ),
            [FindingCode::SubscriptionHomeMissing]
        );
    }

    #[test]
    fn attendance_values_are_validated_before_publication() {
        assert_eq!(
            codes(
                "description: d\nrole: responder\nsubscriptions: ['*']\nsubscription_home: project\nsubscription_attendance: public\n",
                Taxonomy::Procedure
            ),
            [FindingCode::DeliverySettingInvalid]
        );
    }

    #[test]
    fn home_identity_metadata_requires_a_subscription() {
        assert_eq!(
            codes(
                "description: d\nrole: responder\nsubscription_identity: subject\n",
                Taxonomy::Procedure
            ),
            [FindingCode::DeliverySettingMisplaced]
        );
    }

    #[test]
    fn parameters_are_read_with_a_role() {
        let fm = Frontmatter::read(
            map(
                "description: d\nrole: builder\nparameters: [{name: slug, required: true}, {name: rest, rest: true}]\n",
            ),
            Some(Taxonomy::Procedure),
        );
        assert_eq!(fm.entry.parameters.len(), 2);
        assert!(
            codes(
                "description: d\nrole: r\nparameters: [{name: a, rest: true}, {name: b}]\n",
                Taxonomy::Procedure
            )
            .contains(&FindingCode::ParametersInvalid)
        );
    }

    fn adr_number_codes(number: &str, stem: &str) -> Vec<FindingCode> {
        check(
            &map(&format!(
                "description: d\ndate: 2026-01-02\nnumber: {number}\n"
            )),
            Some(&format!(
                "description: d\ndate: 2026-01-02\nnumber: {number}\n"
            )),
            Some(Taxonomy::Adr),
            stem,
        )
        .into_iter()
        .map(|(code, _)| code)
        .collect()
    }

    #[test]
    fn an_adr_number_with_leading_zeros_is_read_as_that_integer() {
        assert!(adr_number_codes("0049", "0049-choice").is_empty());
    }

    #[test]
    fn an_adr_number_with_leading_zeros_is_never_read_as_octal() {
        assert!(adr_number_codes("0010", "0010-choice").is_empty());
    }

    #[test]
    fn an_adr_number_with_leading_zeros_still_has_to_match_its_prefix() {
        assert_eq!(
            adr_number_codes("0049", "0048-choice"),
            [FindingCode::AdrNumberInvalid]
        );
    }

    #[test]
    fn a_quoted_adr_number_is_refused() {
        assert_eq!(
            adr_number_codes("'1'", "0001-choice"),
            [FindingCode::AdrNumberInvalid]
        );
    }

    #[test]
    fn a_quoted_adr_number_with_leading_zeros_is_refused() {
        assert_eq!(
            adr_number_codes("\"0049\"", "0049-choice"),
            [FindingCode::AdrNumberInvalid]
        );
    }

    #[test]
    fn adr_needs_a_date_and_a_number_matching_its_prefix() {
        let ok = check(
            &map("description: d\ndate: 2026-01-02\nnumber: 7\n"),
            Some("description: d\ndate: 2026-01-02\nnumber: 7\n"),
            Some(Taxonomy::Adr),
            "0007-x",
        );
        assert!(ok.is_empty(), "{ok:?}");
        let bad = check(
            &map("description: d\nnumber: 8\n"),
            Some("description: d\nnumber: 8\n"),
            Some(Taxonomy::Adr),
            "0007-x",
        );
        assert_eq!(bad.len(), 2);
    }

    #[test]
    fn delivered_by_must_be_a_non_empty_list_of_slugs() {
        assert_eq!(
            codes("description: d\ndelivered_by: []\n", Taxonomy::Spec),
            [FindingCode::DeliveredByInvalid]
        );
        assert_eq!(
            codes("description: d\ndelivered_by: [Bad Slug]\n", Taxonomy::Spec),
            [FindingCode::PendingSlugInvalid]
        );
    }

    #[test]
    fn type_patterns_follow_the_grammar() {
        for ok in ["*", "a", "a.b", "a.b.*"] {
            assert!(is_type_pattern(ok), "{ok}");
        }
        for bad in ["", "a.", "a*", "*.a", "a..b", "a b"] {
            assert!(!is_type_pattern(bad), "{bad}");
        }
    }

    #[test]
    fn visibility_parses_orders_and_validates_all_three_levels() {
        assert_eq!(Visibility::default(), Visibility::Internal);
        assert!(Visibility::Local < Visibility::Internal);
        assert!(Visibility::Internal < Visibility::Public);
        for (raw, expected) in [
            ("local", Visibility::Local),
            ("internal", Visibility::Internal),
            ("public", Visibility::Public),
        ] {
            assert_eq!(Visibility::parse(raw), Some(expected));
            assert_eq!(expected.as_str(), raw);
            let fm = Frontmatter::read(
                map(&format!("description: d\nvisibility: {raw}\n")),
                Some(Taxonomy::Policy),
            );
            assert_eq!(fm.visibility, expected);
            assert!(
                codes(
                    &format!("description: d\nvisibility: {raw}\n"),
                    Taxonomy::Policy
                )
                .is_empty(),
                "{raw}"
            );
        }
        assert_eq!(Visibility::parse("secret"), None);
        assert_eq!(
            Frontmatter::read(map("description: d\n"), Some(Taxonomy::Policy)).visibility,
            Visibility::Internal
        );
        assert_eq!(
            codes("description: d\nvisibility: secret\n", Taxonomy::Policy),
            [FindingCode::VisibilityInvalid]
        );
    }

    #[test]
    fn jail_declaration_parses_and_rejects_malformed_or_misplaced_entries() {
        let valid = "\
description: Help desk procedure.
jail:
  tools:
    - docs: index
    - docs: get
    - mcp:
        server: erpnext
        tool: get_order_status
    - cli: shipment-status
";
        assert!(codes(valid, Taxonomy::Procedure).is_empty());
        let fm = Frontmatter::read(map(valid), Some(Taxonomy::Procedure));
        assert_eq!(
            fm.entry.jail,
            Some(JailSpec {
                tools: vec![
                    JailTool::Docs(JailDocsOp::Index),
                    JailTool::Docs(JailDocsOp::Get),
                    JailTool::Mcp {
                        server: ProjectSlug::parse("erpnext").unwrap(),
                        tool: "get_order_status".into(),
                    },
                    JailTool::Cli(ProjectSlug::parse("shipment-status").unwrap()),
                ]
            })
        );
        // Non-procedure snippet with `jail` is rejected as misplaced.
        assert_eq!(
            codes(valid, Taxonomy::Policy),
            [FindingCode::ProcedureFieldMisplaced]
        );
        for bad in [
            "description: d\njail: true\n",
            "description: d\njail: {}\n",
            "description: d\njail:\n  tools: []\n",
            "description: d\njail:\n  tools:\n    - docs: validate\n",
            "description: d\njail:\n  tools:\n    - mcp: { server: erpnext, tool: 'order*' }\n",
            "description: d\njail:\n  tools:\n    - bash: ls\n",
            "description: d\njail:\n  tools:\n    - docs: get\n    - docs: get\n",
            "description: d\njail:\n  extra: 1\n  tools:\n    - docs: get\n",
        ] {
            assert_eq!(
                codes(bad, Taxonomy::Procedure),
                [FindingCode::JailInvalid],
                "expected JailInvalid for:\n{bad}"
            );
        }
    }
}
