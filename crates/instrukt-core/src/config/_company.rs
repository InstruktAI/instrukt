//! A company home's members and connector declarations
//! (`company-homes`, "Members"; `slack-connector`, "Declaration").

use std::collections::BTreeMap;

use serde_yaml_ng::Value;

use instrukt_connector::{CHANNEL_AGENTS, Declaration, Rule};

use super::_agents::COMPANY_AGENT_ROLE;
use super::_connectors::{ConnectorAdmit, DeclaredConnector, SessionScope};
use super::_error::{ConfigError, FindingKind};
use super::_identity::company_key_from_repository;
use super::_interpolate::{join, key_text};
use super::_schema::KeyFinding;
use crate::cron::{CatchUp, normalize_cron_expr, parse_iana_timezone};
use crate::ids::{ProjectSlug, RoleName, SnippetId};

/// Why an empty `profiles` list is a finding.
pub(super) const EMPTY_PROFILES: &str = "lists no profile; name the profiles its sessions start on, or remove profiles to use the machine-wide order";

/// Structural validation of a company document's `profiles` list without
/// consulting machine-local `agents.yaml`: refuses an empty list or any entry
/// that is not a valid profile name.
pub(super) fn check_profiles_structure(value: &Value, out: &mut Vec<KeyFinding>) {
    let Some(names) = value.as_sequence() else {
        return;
    };
    if names.is_empty() {
        out.push(finding(
            "profiles",
            FindingKind::InvalidValue,
            format!("profiles {EMPTY_PROFILES}"),
        ));
        return;
    }
    for (i, name) in names.iter().enumerate() {
        let Some(name) = name.as_str() else {
            continue;
        };
        if crate::ids::ProfileName::parse(name).is_err() {
            out.push(finding(
                &format!("profiles[{i}]"),
                FindingKind::InvalidValue,
                format!("`{name}` is not a valid profile name"),
            ));
        }
    }
}

/// The findings of a company home's `profiles` against the profiles the
/// machine's `agents.yaml` declares: each name it does not declare, and an
/// empty list. Each names the company.
pub(super) fn check_profiles(
    company: &ProjectSlug,
    value: &Value,
    declared: &Result<super::Agents, ConfigError>,
    out: &mut Vec<KeyFinding>,
) {
    let Some(names) = value.as_sequence() else {
        return;
    };
    if names.is_empty() {
        out.push(finding(
            "profiles",
            FindingKind::InvalidValue,
            format!("company {company} {EMPTY_PROFILES}"),
        ));
        return;
    }
    let declared = match declared {
        Ok(declared) => declared,
        Err(error) => {
            out.push(finding(
                "profiles",
                FindingKind::InvalidValue,
                format!(
                    "company {company} names profiles, and the machine's agents.yaml that declares them cannot be read: {error}"
                ),
            ));
            return;
        }
    };
    for (i, name) in names.iter().enumerate() {
        let Some(name) = name.as_str() else {
            continue;
        };
        let known = crate::ids::ProfileName::parse(name)
            .ok()
            .is_some_and(|name| declared.profiles.contains_key(&name));
        if !known {
            out.push(finding(
                &format!("profiles[{i}]"),
                FindingKind::UnresolvedReference,
                format!(
                    "company {company} names profile `{name}`, which the machine's agents.yaml does not declare"
                ),
            ));
        }
    }
}

/// One person as a company home lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The member's key in the company's list.
    pub key: ProjectSlug,
    /// The display name; the key when omitted.
    pub name: String,
    /// The person's email address, by which a speaker finds their entry.
    pub email: String,
    /// `${NAME}` references to the person's own tool logins.
    pub credentials: BTreeMap<String, String>,
}

/// A company's member list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Members(Vec<Member>);

impl Members {
    pub fn iter(&self) -> impl Iterator<Item = &Member> {
        self.0.iter()
    }

    /// The one member whose email address equals `email`, compared without
    /// regard to case, by lookup in this company's list alone.
    pub fn by_email(&self, email: &str) -> Option<&Member> {
        self.0
            .iter()
            .find(|member| member.email.to_lowercase() == email.to_lowercase())
    }
}

fn member_credentials_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let mut value = schemars::json_schema!({
        "description": "The person's own login for that tool, never a literal value"
    });
    super::_schema::company_secret_field(&mut value);
    schemars::json_schema!({
        "type": "object",
        "additionalProperties": value.to_value()
    })
}

/// One person, under a member key unique within the company that follows the grammar of a project slug.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct MemberWire {
    /// The person's display name; the member key when omitted.
    #[serde(default)]
    #[schemars(regex(pattern = super::_schema::NON_BLANK_PATTERN))]
    name: Option<String>,
    /// The person's email address, by which a speaker's entry is found; two addresses differing only in case are one, and an address is listed by at most one member.
    #[schemars(regex(pattern = "@"))]
    email: String,
    /// The person's own logins for the company's tools, keyed by the name an `mcp.<name>.credential` gives.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(schema_with = "member_credentials_schema")]
    credentials: BTreeMap<String, String>,
}

/// The editor schema of a company home's `members`, admitting what
/// [`check_members`] admits but for an address two members list, which no
/// JSON Schema can compare across entries.
pub(super) fn members_schema() -> serde_json::Value {
    let mut schema = super::_schema::schema_for::<BTreeMap<String, MemberWire>>();
    schema["description"] = serde_json::json!(
        "The company's people, keyed by member: what a provider cannot supply, \
         a person's own stored logins for the company's tools. An entry carries no role \
         and grants nothing."
    );
    schema["propertyNames"] = serde_json::json!({
        "type": "string",
        "pattern": "^[a-z0-9][a-z0-9._-]*$",
    });
    schema
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
struct CommonConnectorWire {
    /// channel handle people address for this connector (for example `@office` or `@tech`); one non-blank line
    #[schemars(regex(pattern = r"^[^\n\r]*\S[^\n\r]*$"))]
    handle: String,
    /// short plain-language description of what this agent handles
    #[serde(default)]
    #[schemars(regex(pattern = super::_schema::NON_BLANK_PATTERN))]
    purpose: Option<String>,
    /// registered connector kind; defaults to the map key when omitted
    #[serde(default)]
    kind: Option<String>,
    /// role assigned to this connector's session(s); defaults to company-agent
    #[serde(default)]
    #[schemars(extend("default" = COMPANY_AGENT_ROLE))]
    role: Option<String>,
    /// who is admitted to address this connector
    #[serde(default)]
    #[schemars(extend("default" = "members"))]
    admit: ConnectorAdmit,
    /// whether each conversation gets its own session or all admitted conversations share one standing session per (company, connector)
    #[serde(default)]
    #[schemars(extend("default" = "conversation"))]
    session_scope: SessionScope,
    /// optional jailed procedure snippet id executed for verified visitors (valid only when `admit: public_visitors`)
    #[serde(default)]
    #[schemars(regex(pattern = super::_schema::NON_BLANK_PATTERN))]
    procedure: Option<String>,
}

/// The editor schema of a company home's `connectors` map: one named entry per
/// connector, defaulting `kind` to the map key when omitted, plus common
/// conversation settings (`role`, `admit`, `session_scope`) derived from
/// [`CommonConnectorWire`] and the provider fields declared by its runtime-installed
/// kind. Each kind's own entry carries the kind's setup, its manifest in full,
/// as its description; a token field says where its value comes from and how
/// that value is written.
pub(super) fn connectors_schema() -> serde_json::Value {
    let base_common = super::_schema::schema_for::<CommonConnectorWire>();
    let reference = |source: &str| {
        let mut schema = schemars::json_schema!({ "description": source });
        super::_schema::company_secret_field(&mut schema);
        schema.to_value()
    };
    let entry_schema = |declaration: &Declaration, kind_required: bool| {
        let mut properties = base_common["properties"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let mut required: Vec<&str> = vec!["handle"];
        properties.insert(
            "kind".to_owned(),
            serde_json::json!({
                "enum": [declaration.key],
                "default": declaration.key,
                "description": "registered connector kind; defaults to the map key when omitted",
            }),
        );
        if kind_required {
            required.push("kind");
        }
        for field in declaration.fields {
            let schema = match field.rule {
                Rule::SecretReference {
                    required: needed,
                    source,
                } => {
                    if needed {
                        required.push(field.name);
                    }
                    reference(source)
                }
                Rule::PositiveCount { default, meaning } => serde_json::json!({
                    "type": "integer",
                    "minimum": 1,
                    "default": default,
                    "description": meaning,
                }),
                Rule::Port {
                    required: needed,
                    meaning,
                } => {
                    if needed {
                        required.push(field.name);
                    }
                    serde_json::json!({
                        "type": "integer",
                        "minimum": 1024,
                        "maximum": 65535,
                        "description": meaning,
                    })
                }
                Rule::Identifier {
                    required: needed,
                    default,
                    format,
                    meaning,
                } => {
                    if needed {
                        required.push(field.name);
                    }
                    let mut prop = serde_json::json!({
                        "type": "string",
                        "pattern": format.json_schema_pattern(),
                        "description": meaning,
                    });
                    if let Some(default_value) = default {
                        prop["default"] = serde_json::json!(default_value);
                    }
                    prop
                }
                Rule::IdentifierSet {
                    required: needed,
                    format,
                    meaning,
                } => {
                    if needed {
                        required.push(field.name);
                    }
                    let mut prop = serde_json::json!({
                        "type": "array",
                        "uniqueItems": true,
                        "items": {
                            "type": "string",
                            "pattern": format.json_schema_pattern(),
                        },
                        "description": meaning,
                    });
                    if needed {
                        prop["minItems"] = serde_json::json!(1);
                    }
                    prop
                }
            };
            properties.insert(field.name.to_owned(), schema);
        }
        let description = if kind_required {
            format!(
                "a further `{key}` connector under its own name; set it up as `connectors.{key}` shows",
                key = declaration.key
            )
        } else {
            setup_text(declaration)
        };
        serde_json::json!({
            "type": "object",
            "description": description,
            "additionalProperties": false,
            "required": required,
            "properties": properties,
        })
    };
    let mut kinds = serde_json::Map::new();
    let mut named_variants = Vec::new();
    for declaration in super::_connectors::declarations() {
        kinds.insert(declaration.key.to_owned(), entry_schema(declaration, false));
        named_variants.push(entry_schema(declaration, true));
    }
    let additional = match named_variants.len() {
        0 => serde_json::json!(false),
        1 => named_variants
            .pop()
            .unwrap_or_else(|| serde_json::json!(false)),
        _ => serde_json::json!({ "anyOf": named_variants }),
    };
    serde_json::json!({
        "type": "object",
        "description": "The connectors the company's people reach its agent through, one named \
            entry each; an entry under a kind's own key, such as `slack`, is of that kind.",
        "additionalProperties": additional,
        "properties": kinds,
    })
}

/// A kind's setup as its schema entry describes it: the setup, then the
/// manifest in full when the kind has one.
fn setup_text(declaration: &Declaration) -> String {
    let setup = declaration.setup.trim_end();
    match declaration.manifest {
        Some(manifest) => format!("{setup}\nManifest:\n{}", manifest.trim_end()),
        None => setup.to_owned(),
    }
}

fn finding(path: &str, kind: FindingKind, message: impl Into<String>) -> KeyFinding {
    KeyFinding::new(path, kind, message)
}

/// The findings of a `members` map.
pub(super) fn check_members(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(members) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of member keys to member entries",
        ));
        return;
    };
    let mut listed: BTreeMap<String, String> = BTreeMap::new();
    for (key, entry) in members {
        let key = key_text(key);
        let at = join(path, &key);
        if ProjectSlug::parse(&key).is_err() {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                "a member key follows the grammar of a project slug",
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
        if !fields.contains_key("email") {
            out.push(finding(
                &join(&at, "email"),
                FindingKind::Missing,
                "missing; the person's email address, by which their own logins are found",
            ));
        }
        for (field, value) in fields {
            let field = key_text(field);
            let field_at = join(&at, &field);
            match field.as_str() {
                "name" if value.as_str().is_some_and(|name| !name.trim().is_empty()) => {}
                "name" => out.push(finding(
                    &field_at,
                    FindingKind::InvalidValue,
                    "expected a nonempty display name",
                )),
                "email" => match value
                    .as_str()
                    .map(str::trim)
                    .filter(|email| email.contains('@'))
                {
                    Some(email) => {
                        // Two addresses that differ only in case are one.
                        let address = email.to_lowercase();
                        if let Some(other) = listed.get(&address) {
                            out.push(finding(
                                &field_at,
                                FindingKind::InvalidValue,
                                format!(
                                    "this email address is also listed by member `{other}`; an address is listed by at most one member"
                                ),
                            ));
                        } else {
                            listed.insert(address, key.clone());
                        }
                    }
                    None => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        "expected the person's email address",
                    )),
                },
                "credentials" => check_credentials(value, &field_at, out),
                _ => out.push(finding(
                    &field_at,
                    FindingKind::UnknownKey,
                    "unknown member field; a member has name, email and credentials",
                )),
            }
        }
    }
}

/// Why a connector's `channel_agents` cannot stand beside its other settings.
fn agents_of_channels_conflict(fields: &serde_yaml_ng::Mapping) -> Option<&'static str> {
    fields.get(CHANNEL_AGENTS)?;
    let text = |name: &str| fields.get(name).and_then(Value::as_str);
    if text("session_scope").and_then(SessionScope::parse) == Some(SessionScope::Company) {
        return Some(
            "`channel_agents` cannot be set with `session_scope: company`, whose one agent serves every channel already",
        );
    }
    (text("admit").and_then(ConnectorAdmit::parse) == Some(ConnectorAdmit::PublicVisitors)).then_some(
        "`channel_agents` cannot be set with `admit: public_visitors`, whose visitors reach no such agent",
    )
}

fn check_credentials(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(credentials) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of tools to ${NAME} references",
        ));
        return;
    };
    for (tool, reference) in credentials {
        if !reference.as_str().is_some_and(super::is_secret_reference) {
            out.push(finding(
                &join(path, &key_text(tool)),
                FindingKind::InvalidValue,
                "expected an exact ${NAME} reference into the home's secrets file; a literal credential is not stored",
            ));
        }
    }
}

/// The findings of a `connectors` map, against the installed kinds and common
/// connector settings.
pub(super) fn check_connectors(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(connectors) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of connectors",
        ));
        return;
    };
    let supported_list = || {
        super::_connectors::declarations()
            .iter()
            .map(|declaration| declaration.key)
            .collect::<Vec<_>>()
            .join(", ")
    };
    for (name, declaration) in connectors {
        let name = key_text(name);
        let at = join(path, &name);
        if ProjectSlug::parse(&name).is_err() {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                "a connector name follows the grammar of a project slug",
            ));
        }
        let Some(fields) = declaration.as_mapping() else {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                "expected a mapping",
            ));
            continue;
        };
        let kind = match fields.get("kind") {
            Some(raw_kind) => {
                let Some(kind_str) = raw_kind.as_str() else {
                    out.push(finding(
                        &join(&at, "kind"),
                        FindingKind::InvalidValue,
                        format!(
                            "expected a connector kind name; supported: {}",
                            supported_list()
                        ),
                    ));
                    continue;
                };
                match super::_connectors::declaration(kind_str) {
                    Some(kind) => kind,
                    None => {
                        out.push(finding(
                            &join(&at, "kind"),
                            FindingKind::InvalidValue,
                            format!(
                                "unsupported connector kind `{kind_str}`; supported: {}",
                                supported_list()
                            ),
                        ));
                        continue;
                    }
                }
            }
            None => match super::_connectors::declaration(&name) {
                Some(kind) => kind,
                None => {
                    out.push(finding(
                        &at,
                        FindingKind::UnknownKey,
                        format!(
                            "unsupported connector; supported kinds: {} (set `kind` for a named connector)",
                            supported_list()
                        ),
                    ));
                    continue;
                }
            },
        };
        if !fields.contains_key("handle") {
            out.push(finding(
                &join(&at, "handle"),
                FindingKind::Missing,
                "missing; the channel handle people address for this connector (for example `@office`)",
            ));
        }
        if let Some(cause) = agents_of_channels_conflict(fields) {
            out.push(finding(
                &join(&at, CHANNEL_AGENTS),
                FindingKind::InvalidValue,
                cause,
            ));
        }
        for field in kind.fields {
            if !fields.contains_key(field.name) {
                match field.rule {
                    Rule::SecretReference { required: true, .. } => {
                        out.push(finding(
                            &join(&at, field.name),
                            FindingKind::Missing,
                            "missing; a ${NAME} reference into the home's secrets file",
                        ));
                    }
                    Rule::Port {
                        required: true,
                        meaning,
                    } => {
                        out.push(finding(
                            &join(&at, field.name),
                            FindingKind::Missing,
                            format!("missing; {meaning}"),
                        ));
                    }
                    Rule::Identifier {
                        required: true,
                        meaning,
                        ..
                    } => {
                        out.push(finding(
                            &join(&at, field.name),
                            FindingKind::Missing,
                            format!("missing; {meaning}"),
                        ));
                    }
                    Rule::IdentifierSet {
                        required: true,
                        meaning,
                        ..
                    } => {
                        out.push(finding(
                            &join(&at, field.name),
                            FindingKind::Missing,
                            format!("missing; {meaning}"),
                        ));
                    }
                    _ => {}
                }
            }
        }
        for (field, value) in fields {
            let field = key_text(field);
            let field_at = join(&at, &field);
            match field.as_str() {
                "handle" => {
                    let valid = value.as_str().is_some_and(|handle| {
                        !handle.trim().is_empty() && !handle.contains('\n') && !handle.contains('\r')
                    });
                    if !valid {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected a non-blank single-line channel handle",
                        ));
                    }
                }
                "purpose" => {
                    let valid = value
                        .as_str()
                        .is_some_and(|purpose| !purpose.trim().is_empty());
                    if !valid {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected a non-blank description of what this agent handles",
                        ));
                    }
                }
                "kind" => {}
                "role" => {
                    if !value
                        .as_str()
                        .is_some_and(|role| RoleName::parse(role).is_ok())
                    {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected a valid role name",
                        ));
                    }
                }
                "admit" => {
                    if !value
                        .as_str()
                        .is_some_and(|v| ConnectorAdmit::parse(v).is_some())
                    {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected `members`, `admins_only`, or `public_visitors`",
                        ));
                    }
                }
                "session_scope" => {
                    if !value
                        .as_str()
                        .is_some_and(|v| SessionScope::parse(v).is_some())
                    {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected `conversation` or `company`",
                        ));
                    }
                }
                "procedure" => {
                    let admit = fields
                        .get("admit")
                        .and_then(Value::as_str)
                        .and_then(ConnectorAdmit::parse)
                        .unwrap_or_default();
                    if admit != ConnectorAdmit::PublicVisitors {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "`procedure` may only be set on connectors with `admit: public_visitors`",
                        ));
                    } else if !value.as_str().is_some_and(|s| SnippetId::parse(s).is_ok()) {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected a valid jailed procedure snippet id",
                        ));
                    }
                }
                _ => match kind.fields.iter().find(|known| known.name == field) {
                    Some(known) => match known.rule {
                        Rule::SecretReference { .. } => {
                            if !value.as_str().is_some_and(super::is_secret_reference) {
                                out.push(finding(
                                    &field_at,
                                    FindingKind::InvalidValue,
                                    "expected an exact ${NAME} reference; a literal token is not stored",
                                ));
                            }
                        }
                        Rule::PositiveCount { meaning, .. } => {
                            if !value.as_u64().is_some_and(|count| count > 0) {
                                out.push(finding(&field_at, FindingKind::InvalidValue, meaning));
                            }
                        }
                        Rule::Port { meaning, .. } => {
                            if !value
                                .as_u64()
                                .is_some_and(|port| (1024..=65535).contains(&port))
                            {
                                out.push(finding(
                                    &field_at,
                                    FindingKind::InvalidValue,
                                    format!("{meaning}; expected a TCP port from 1024 to 65535"),
                                ));
                            }
                        }
                        Rule::Identifier {
                            format, meaning, ..
                        } => {
                            if !value.as_str().is_some_and(|s| format.is_valid(s)) {
                                out.push(finding(
                                    &field_at,
                                    FindingKind::InvalidValue,
                                    format!("{meaning}; expected {}", format.expected_description()),
                                ));
                            }
                        }
                        Rule::IdentifierSet {
                            required: needed,
                            format,
                            meaning,
                        } => {
                            let valid = value.as_sequence().is_some_and(|seq| {
                                if needed && seq.is_empty() {
                                    return false;
                                }
                                let mut seen = std::collections::BTreeSet::new();
                                seq.iter().all(|item| {
                                    item.as_str()
                                        .filter(|s| format.is_valid(s))
                                        .is_some_and(|s| seen.insert(s))
                                })
                            });
                            if !valid {
                                out.push(finding(
                                    &field_at,
                                    FindingKind::InvalidValue,
                                    format!(
                                        "{meaning}; expected a list of distinct values matching {}",
                                        format.expected_description()
                                    ),
                                ));
                            }
                        }
                    },
                    None => out.push(finding(
                        &field_at,
                        FindingKind::UnknownKey,
                        format!(
                            "unknown field; {} takes {}, handle, purpose, kind, role, admit and session_scope",
                            kind.key,
                            listed(kind)
                        ),
                    )),
                },
            }
        }
    }
}

/// A kind's field names, as a sentence lists them: `a, b and c`.
fn listed(kind: &Declaration) -> String {
    let names: Vec<&str> = kind.fields.iter().map(|field| field.name).collect();
    match names.split_last() {
        None => String::new(),
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

fn invalid(key: &str, message: &str) -> ConfigError {
    ConfigError::InvalidValue {
        key: key.into(),
        message: message.into(),
    }
}

/// The member list of a company document's `members` value.
pub(super) fn members(raw: Option<&Value>) -> Result<Members, ConfigError> {
    let Some(raw) = raw else {
        return Ok(Members::default());
    };
    let mut found = Vec::new();
    check_members(raw, "members", &mut found);
    if let Some(first) = found.first() {
        return Err(invalid(&first.key, &first.message));
    }
    let decoded: BTreeMap<String, MemberWire> =
        serde_yaml_ng::from_value(raw.clone()).map_err(|_| {
            invalid(
                "members",
                "expected a mapping of member keys to member entries",
            )
        })?;
    let mut members = Vec::with_capacity(decoded.len());
    for (key, wire) in decoded {
        let key = ProjectSlug::parse(&key).map_err(|e| invalid("members", &e.to_string()))?;
        let name = wire.name.unwrap_or_else(|| key.to_string());
        members.push(Member {
            key,
            name,
            email: wire.email.trim().to_owned(),
            credentials: wire.credentials,
        });
    }
    Ok(Members(members))
}

/// The connectors a company document's `connectors` value declares, each
/// as declared, references unresolved.
pub(super) fn connectors(raw: Option<&Value>) -> Result<Vec<DeclaredConnector>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    check_connectors(raw, "connectors", &mut found);
    if let Some(first) = found.first() {
        return Err(invalid(&first.key, &first.message));
    }
    raw.as_mapping()
        .into_iter()
        .flatten()
        .map(|(key, entry)| {
            let name = key_text(key);
            let common: CommonConnectorWire = serde_yaml_ng::from_value(entry.clone())
                .map_err(|_| invalid(&join("connectors", &name), "expected a connector mapping"))?;
            let role_str = common.role.as_deref().unwrap_or(COMPANY_AGENT_ROLE);
            let role = RoleName::parse(role_str)
                .map_err(|e| invalid(&join("connectors", &join(&name, "role")), &e.to_string()))?;
            let procedure = common
                .procedure
                .as_deref()
                .map(|raw| {
                    SnippetId::parse(raw).map_err(|e| {
                        invalid(
                            &join("connectors", &join(&name, "procedure")),
                            &e.to_string(),
                        )
                    })
                })
                .transpose()?;
            Ok(DeclaredConnector {
                handle: common.handle.trim().to_owned(),
                purpose: common.purpose.map(|text| text.trim().to_owned()),
                kind: common.kind.unwrap_or_else(|| name.clone()),
                key: name,
                role,
                admit: common.admit,
                session_scope: common.session_scope,
                procedure,
                entry: entry.clone(),
            })
        })
        .collect()
}

/// One company procedure declared under `company.yaml`'s `procedures.<key>` map
/// (`project/instrukt/spec/feature/configuration/company-homes`, "Company procedures").
/// Each entry carries a `procedure` and at least one of `schedule` or
/// `subscriptions` (both may appear together).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredCompanyProcedure {
    pub key: ProjectSlug,
    pub procedure: SnippetId,
    pub schedule: Option<String>,
    pub catch_up: Option<CatchUp>,
    pub subscriptions: Vec<String>,
    pub identity: crate::subscription::SubscriptionIdentity,
    pub enabled: bool,
    pub role: Option<RoleName>,
}

/// The editor schema of a company home's optional `timezone` key.
pub(super) fn timezone_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "string",
        "pattern": super::_schema::NON_BLANK_PATTERN,
        "description": "Optional IANA timezone identifier for this company's scheduled procedures \
            (for example `Europe/Lisbon` or `UTC`). Falls back to the host computer's local \
            timezone when omitted.",
    })
}

/// The editor schema of a company home's optional `procedures` map.
/// Pure and home-independent; directs callers to `instrukt docs index --areas procedure`
/// to discover delivered published procedures and any advisory default schedules or
/// subscriptions.
pub(super) fn procedures_schema() -> serde_json::Value {
    use super::_schema::NON_BLANK_PATTERN;
    serde_json::json!({
        "type": "object",
        "description": "Company procedures configured independently of `modules.todos`, \
            keyed by a company-unique slug (`^[a-z0-9][a-z0-9._-]*$`). Each entry declares \
            `procedure` and at least one of `schedule` or `subscriptions` (both may appear \
            together). Discover available published procedures and any advisory \
            `default_schedule` / `default_catch_up` / `default_subscriptions` metadata with \
            `instrukt docs index --areas procedure` (optionally filtered by `--domain <domain>` \
            or `--project company-<name>`).",
        "propertyNames": {"type": "string", "pattern": "^[a-z0-9][a-z0-9._-]*$"},
        "additionalProperties": {
            "type": "object",
            "description": "One company procedure entry (scheduled, company-scoped event-subscribed, or both).",
            "additionalProperties": false,
            "required": ["procedure"],
            "anyOf": [
                {"required": ["schedule"]},
                {"required": ["subscriptions"]},
            ],
            "properties": {
                "procedure": {
                    "type": "string",
                    "pattern": NON_BLANK_PATTERN,
                    "description": "Canonical snippet ID of a procedure in any published domain \
                        (for example `erpnext/procedure/overdue-invoice-digest`) or in this \
                        company's own repository (`project/company-<name>/procedure/...`). \
                        `system/...` and other projects/companies are refused. Discover \
                        delivered procedures with `instrukt docs index --areas procedure`.",
                },
                "schedule": {
                    "type": "string",
                    "pattern": NON_BLANK_PATTERN,
                    "description": "Optional five-field cron expression (`minute hour day month \
                        weekday`) evaluated in this company's `timezone` (or the host computer's \
                        local timezone when `timezone` is omitted). At least one of `schedule` \
                        or `subscriptions` is required.",
                },
                "subscriptions": {
                    "type": "array",
                    "minItems": 1,
                    "items": {
                        "type": "string",
                        "pattern": NON_BLANK_PATTERN,
                    },
                    "description": "Optional non-empty list of event type patterns (exact dotted \
                        name, whole-segment prefix `.*`, or `*`) matching admitted domain events \
                        scoped strictly to this company's own `company:<name>` origin. At least \
                        one of `schedule` or `subscriptions` is required.",
                },
                "catch_up": {
                    "type": "string",
                    "enum": ["once", "skip"],
                    "default": "once",
                    "description": "Missed-run policy when a wake arrives after one or more \
                        scheduled occurrences passed: `once` emits at most one catch-up run; \
                        `skip` drops missed runs. Permitted only when `schedule` is present.",
                },
                "enabled": {
                    "type": "boolean",
                    "default": true,
                    "description": "Whether this company procedure is active; `false` pauses \
                        both schedule evaluation and company-scoped event subscription matching \
                        while preserving all other fields.",
                },
                "role": {
                    "type": "string",
                    "pattern": NON_BLANK_PATTERN,
                    "default": "event-handler",
                    "description": "Optional role overriding the standing default (`event-handler`, \
                        or the referenced procedure's own declared role when present).",
                },
                "identity": {
                    "type": "string",
                    "enum": ["home", "subject"],
                    "default": "home",
                    "description": "Optional subscription session identity for `subscriptions` \
                        entries: `home` (one standing session per company home, default) or \
                        `subject` (one isolated session per event subject). Refused on \
                        schedule-only entries.",
                },
            },
        },
    })
}

/// Structural findings of a company document's `timezone` key.
pub(super) fn check_timezone(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(raw) = value.as_str() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected an IANA timezone identifier string (for example `Europe/Lisbon`)",
        ));
        return;
    };
    if let Err(message) = parse_iana_timezone(raw) {
        out.push(finding(path, FindingKind::InvalidValue, message));
    }
}

/// The parsed optional `timezone` of a company document.
pub(super) fn timezone(raw: Option<&Value>) -> Result<Option<String>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let mut found = Vec::new();
    check_timezone(raw, "timezone", &mut found);
    if let Some(first) = found.first() {
        return Err(invalid(&first.key, &first.message));
    }
    Ok(raw.as_str().map(str::to_owned))
}

/// Structural findings of a company document's `procedures` map (keys, types,
/// cron grammar, event type patterns, conditional `catch_up`, enabled, role,
/// procedure taxonomy, and `system/...` refusal). Company-specific reach for
/// `project/<slug>/...` is checked by [`check_procedures_reach`].
pub(super) fn check_procedures(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(procedures) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of slug keys to company procedure entries",
        ));
        return;
    };
    for (key, entry) in procedures {
        let key = key_text(key);
        let at = join(path, &key);
        if ProjectSlug::parse(&key).is_err() {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                "a company procedure key follows the grammar of a project slug",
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
        if !fields.contains_key("procedure") {
            out.push(finding(
                &join(&at, "procedure"),
                FindingKind::Missing,
                "missing; canonical snippet ID of the procedure to run",
            ));
        }
        let has_schedule = fields.contains_key("schedule");
        let has_subscriptions = fields.contains_key("subscriptions");
        if !has_schedule && !has_subscriptions {
            out.push(finding(
                &at,
                FindingKind::Missing,
                "missing trigger; declare `schedule`, `subscriptions`, or both",
            ));
        }
        for (field, value) in fields {
            let field = key_text(field);
            let field_at = join(&at, &field);
            match field.as_str() {
                "procedure" => match value.as_str().and_then(|s| SnippetId::parse(s).ok()) {
                    Some(id) => {
                        if id.taxonomy() != Some("procedure") {
                            out.push(finding(
                                &field_at,
                                FindingKind::InvalidValue,
                                format!("`{id}` is not a procedure snippet ID"),
                            ));
                        } else if id.domain().as_ref().map(|d| d.as_str()) == Some("system") {
                            out.push(finding(
                                &field_at,
                                FindingKind::InvalidValue,
                                "system procedures cannot be configured in company.yaml",
                            ));
                        }
                    }
                    None => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        "expected a canonical procedure snippet ID (for example `erpnext/procedure/...` or `project/company-<name>/procedure/...`)",
                    )),
                },
                "schedule" => match value.as_str() {
                    Some(expr) => {
                        if let Err(error) = normalize_cron_expr(expr) {
                            out.push(finding(&field_at, FindingKind::InvalidValue, error.to_string()));
                        }
                    }
                    None => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        "expected a five-field cron expression string",
                    )),
                },
                "subscriptions" => match value.as_sequence() {
                    Some(items) if !items.is_empty() => {
                        for (index, item) in items.iter().enumerate() {
                            match item.as_str() {
                                Some(pattern) => {
                                    if let Err(error) =
                                        crate::event_type::TypePattern::parse(pattern)
                                    {
                                        out.push(finding(
                                            &format!("{field_at}[{index}]"),
                                            FindingKind::InvalidValue,
                                            format!("invalid event type pattern `{pattern}`: {error}"),
                                        ));
                                    }
                                }
                                None => out.push(finding(
                                    &format!("{field_at}[{index}]"),
                                    FindingKind::InvalidValue,
                                    "expected an event type pattern string (exact dotted name, whole-segment `.*`, or `*`)",
                                )),
                            }
                        }
                    }
                    _ => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        "expected a non-empty list of event type patterns (exact dotted name, whole-segment `.*`, or `*`)",
                    )),
                },
                "catch_up" => {
                    if !has_schedule {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "`catch_up` is permitted only when `schedule` is declared on the same entry",
                        ));
                    } else if !value.as_str().is_some_and(|raw| CatchUp::parse(raw).is_some()) {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected `once` or `skip`",
                        ));
                    }
                }
                "enabled" => {
                    if !value.is_bool() {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected true or false",
                        ));
                    }
                }
                "role" => {
                    if !value.as_str().is_some_and(|role| RoleName::parse(role).is_ok()) {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected a valid non-blank role name",
                        ));
                    }
                }
                "identity" => {
                    if !has_subscriptions {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "`identity` is permitted only when `subscriptions` is declared on the same entry",
                        ));
                    } else if !value
                        .as_str()
                        .is_some_and(|raw| matches!(raw, "home" | "subject"))
                    {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            "expected `home` or `subject`",
                        ));
                    }
                }
                _ => out.push(finding(
                    &field_at,
                    FindingKind::UnknownKey,
                    "unknown company procedure field; expected procedure, schedule, subscriptions, catch_up, enabled, role or identity",
                )),
            }
        }
    }
}

/// Checks company-scoped reach of `procedures.<key>.procedure` entries:
/// a `project/<slug>/procedure/...` reference must belong to this company's own
/// repository (`company-<name>`).
pub(super) fn check_procedures_reach(
    company: &ProjectSlug,
    value: &Value,
    out: &mut Vec<KeyFinding>,
) {
    let Some(procedures) = value.get("procedures").and_then(Value::as_mapping) else {
        return;
    };
    for (key, entry) in procedures {
        let Some(entry_key) = key.as_str() else {
            continue;
        };
        let Some(raw_id) = entry.get("procedure").and_then(Value::as_str) else {
            continue;
        };
        let Ok(id) = SnippetId::parse(raw_id) else {
            continue;
        };
        if id.taxonomy() != Some("procedure") {
            continue;
        }
        if let Some(slug) = id.project_slug()
            && company_key_from_repository(&slug).as_ref() != Some(company)
        {
            out.push(finding(
                &join("procedures", &join(entry_key, "procedure")),
                FindingKind::InvalidValue,
                format!(
                    "procedure `{id}` belongs to project `{slug}`, outside company `{company}`; reference a published domain procedure or `project/company-{company}/procedure/...`"
                ),
            ));
        }
    }
}

/// The company procedures a company document's `procedures` map declares,
/// sorted deterministically by entry key.
pub(super) fn procedures(
    raw: Option<&Value>,
    company: Option<&ProjectSlug>,
) -> Result<Vec<DeclaredCompanyProcedure>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    check_procedures(raw, "procedures", &mut found);
    if let Some(company) = company {
        let mut wrapper = serde_yaml_ng::Mapping::new();
        wrapper.insert(Value::String("procedures".to_owned()), raw.clone());
        check_procedures_reach(company, &Value::Mapping(wrapper), &mut found);
    }
    if let Some(first) = found.first() {
        return Err(invalid(&first.key, &first.message));
    }
    let mut entries = Vec::new();
    for (key, entry) in raw.as_mapping().into_iter().flatten() {
        let key_str = key_text(key);
        let slug = ProjectSlug::parse(&key_str)
            .map_err(|e| invalid(&join("procedures", &key_str), &e.to_string()))?;
        let proc_raw = entry
            .get("procedure")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(&join("procedures", &join(&key_str, "procedure")), "missing"))?;
        let procedure = SnippetId::parse(proc_raw).map_err(|e| {
            invalid(
                &join("procedures", &join(&key_str, "procedure")),
                &e.to_string(),
            )
        })?;
        let schedule = match entry.get("schedule").and_then(Value::as_str) {
            Some(sched_raw) => Some(normalize_cron_expr(sched_raw).map_err(|e| {
                invalid(
                    &join("procedures", &join(&key_str, "schedule")),
                    &e.to_string(),
                )
            })?),
            None => None,
        };
        let catch_up = if schedule.is_some() {
            Some(match entry.get("catch_up").and_then(Value::as_str) {
                Some(raw) => CatchUp::parse(raw).ok_or_else(|| {
                    invalid(
                        &join("procedures", &join(&key_str, "catch_up")),
                        "expected `once` or `skip`",
                    )
                })?,
                None => CatchUp::Once,
            })
        } else {
            None
        };
        let subscriptions = match entry.get("subscriptions").and_then(Value::as_sequence) {
            Some(items) => items
                .iter()
                .map(|item| {
                    let raw = item.as_str().ok_or_else(|| {
                        invalid(
                            &join("procedures", &join(&key_str, "subscriptions")),
                            "expected event type pattern strings",
                        )
                    })?;
                    crate::event_type::TypePattern::parse(raw).map_err(|e| {
                        invalid(
                            &join("procedures", &join(&key_str, "subscriptions")),
                            &e.to_string(),
                        )
                    })?;
                    Ok(raw.to_owned())
                })
                .collect::<Result<Vec<_>, ConfigError>>()?,
            None => Vec::new(),
        };
        let enabled = entry
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let role = match entry.get("role").and_then(Value::as_str) {
            Some(raw) => Some(RoleName::parse(raw).map_err(|e| {
                invalid(&join("procedures", &join(&key_str, "role")), &e.to_string())
            })?),
            None => None,
        };
        let identity = match entry.get("identity").and_then(Value::as_str) {
            Some("subject") => crate::subscription::SubscriptionIdentity::Subject,
            Some("home") | None => crate::subscription::SubscriptionIdentity::Home,
            Some(_) => {
                return Err(invalid(
                    &join("procedures", &join(&key_str, "identity")),
                    "expected `home` or `subject`",
                ));
            }
        };
        entries.push(DeclaredCompanyProcedure {
            key: slug,
            procedure,
            schedule,
            catch_up,
            subscriptions,
            identity,
            enabled,
            role,
        });
    }
    entries.sort_by(|a, b| a.key.as_str().cmp(b.key.as_str()));
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    fn judged(
        value: &str,
        check: fn(&Value, &str, &mut Vec<KeyFinding>),
        path: &str,
    ) -> Vec<(String, FindingKind)> {
        let mut out = Vec::new();
        check(&yaml(value), path, &mut out);
        out.into_iter().map(|f| (f.key, f.kind)).collect()
    }

    #[test]
    fn an_email_address_finds_the_one_member_listing_it_regardless_of_case() {
        let members = members(Some(&yaml(
            "alex: {name: Alex, email: Alex@Example.com, credentials: {erp: '${ALEX_ERP}'}}\nsam: {email: sam@example.com}\n",
        )))
        .unwrap();
        let alex = members.by_email("alex@example.com").unwrap();
        assert_eq!(alex.key, ProjectSlug::parse("alex").unwrap());
        // Without a display name, the member is named by their key.
        let sam = members.by_email("SAM@example.com").unwrap();
        assert_eq!(ProjectSlug::parse(&sam.name).as_ref(), Ok(&sam.key));
        assert_eq!(members.by_email("other@example.com"), None);
    }

    /// Whether `channel_agents` is refused beside `setting`.
    fn channel_agents_conflict_with(setting: &str) -> bool {
        let fields = yaml(&format!("{{channel_agents: [C1], {setting}}}"));
        agents_of_channels_conflict(fields.as_mapping().unwrap()).is_some()
    }

    #[test]
    fn a_connector_with_one_agent_for_everything_takes_no_agents_of_channels() {
        assert!(channel_agents_conflict_with("session_scope: company"));
        assert!(!channel_agents_conflict_with("session_scope: conversation"));
    }

    #[test]
    fn a_connector_for_public_visitors_takes_no_agents_of_channels() {
        assert!(channel_agents_conflict_with("admit: public_visitors"));
        assert!(!channel_agents_conflict_with("admit: admins_only"));
    }

    #[test]
    fn a_slack_declaration_needs_handle_both_references_and_a_positive_context() {
        use FindingKind::{InvalidValue, Missing, UnknownKey};
        crate::config::_connectors::install_fixture();
        assert_eq!(
            judged(
                "slack: {app_token: literal, context_messages: 0, extra: 1}\nteams: {}\n",
                check_connectors,
                "connectors"
            ),
            [
                ("connectors.slack.handle".to_owned(), Missing),
                ("connectors.slack.bot_token".to_owned(), Missing),
                ("connectors.slack.app_token".to_owned(), InvalidValue),
                ("connectors.slack.context_messages".to_owned(), InvalidValue),
                ("connectors.slack.extra".to_owned(), UnknownKey),
                ("connectors.teams".to_owned(), UnknownKey),
            ]
        );
        // Handle and both references suffice; optional non-blank purpose is accepted.
        assert_eq!(
            judged(
                "slack: {handle: '@office', app_token: '${A}', bot_token: '${B}'}\n",
                check_connectors,
                "connectors"
            ),
            []
        );
        assert_eq!(
            judged(
                "slack: {handle: '@office', purpose: 'General company support', app_token: '${A}', bot_token: '${B}'}\n",
                check_connectors,
                "connectors"
            ),
            []
        );
        // Blank or multiline handle and blank purpose are refused.
        assert_eq!(
            judged(
                "slack: {handle: '   ', purpose: '  ', app_token: '${A}', bot_token: '${B}'}\ntech: {kind: slack, handle: \"@tech\\nextra\", app_token: '${A}', bot_token: '${B}'}\n",
                check_connectors,
                "connectors"
            ),
            [
                ("connectors.slack.handle".to_owned(), InvalidValue),
                ("connectors.slack.purpose".to_owned(), InvalidValue),
                ("connectors.tech.handle".to_owned(), InvalidValue),
            ]
        );
    }

    #[test]
    fn missing_or_shared_addresses_literal_credentials_and_unknown_fields_are_findings() {
        use FindingKind::{InvalidValue, Missing, UnknownKey};
        assert_eq!(
            judged(
                "a: {email: a@example.com, credentials: {erp: plain}, slack: U1}\nb: {email: A@EXAMPLE.COM}\nc: {name: C}\n",
                check_members,
                "members"
            ),
            [
                ("members.a.credentials.erp".to_owned(), InvalidValue),
                ("members.a.slack".to_owned(), UnknownKey),
                ("members.b.email".to_owned(), InvalidValue),
                ("members.c.email".to_owned(), Missing),
            ]
        );
    }
}
