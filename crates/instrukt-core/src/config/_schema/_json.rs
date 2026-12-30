//! The configuration schema rendered as JSON Schema: the project layer's
//! editor schema, each layer's schema, and the text `instrukt config schema`
//! prints, all from the same schema [`check`](super::check) validates with.

use std::collections::BTreeMap;

use serde_json::json;

use super::super::_effective::WatchedRef;
use super::super::_module::Module;
use super::{LayerKind, Node, Rule, Shape, schema};

/// Shipped blueprint engine adapters permitted in a project layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(in crate::config) enum ShippedBlueprintEngine {
    Graphify,
}

/// Machine wake-up switch (`ticks`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(in crate::config) enum OnOff {
    On,
    Off,
}

/// Literal boolean `false` variant for `board: false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::config) struct BoardFalse;

impl<'de> serde::Deserialize<'de> for BoardFalse {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = bool::deserialize(deserializer)?;
        if value {
            return Err(serde::de::Error::custom("expected false"));
        }
        Ok(Self)
    }
}

impl schemars::JsonSchema for BoardFalse {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "BoardFalse".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "const": false })
    }
}

/// GitHub project `<owner>/<number>` for todo reflection, or `false`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub(in crate::config) enum BoardWire {
    Disabled(BoardFalse),
    Project(#[schemars(regex(pattern = "^[A-Za-z0-9-]+/[0-9]*[1-9][0-9]*$"))] String),
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub(in crate::config) struct SchemaVersionWire(
    #[schemars(range(min = 1))] pub(in crate::config) u64,
);

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub(in crate::config) struct MachineIdWire(
    #[schemars(regex(pattern = "^[0-9a-f]{16,64}$"))] pub(in crate::config) String,
);

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub(in crate::config) struct PortWire(
    #[schemars(range(min = 1, max = 65535))] pub(in crate::config) u16,
);

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub(in crate::config) struct NatsUrlWire(
    #[schemars(regex(pattern = r"^nats://127\.0\.0\.1:[1-9][0-9]*$"))]
    pub(in crate::config) String,
);

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub(in crate::config) struct NatsClusterUrlWire(
    #[schemars(regex(pattern = super::super::_nats::NATS_CLUSTER_URL_PATTERN))]
    pub(in crate::config) String,
);

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub(in crate::config) struct IngressUrlWire(
    #[schemars(extend("format" = "uri"))] pub(in crate::config) String,
);

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub(in crate::config) struct CompanyDisplayNameWire(
    #[schemars(regex(pattern = r"^[^\n\r]*\S[^\n\r]*$"))] pub(in crate::config) String,
);

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub(in crate::config) struct BranchPrefixWire(
    #[schemars(length(min = 1), regex(pattern = r"\S"))] pub(in crate::config) String,
);

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub(in crate::config) struct RegenerableEntryWire(
    #[schemars(length(min = 1))] pub(in crate::config) String,
);

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub(in crate::config) struct RetentionWindowWire(
    #[schemars(
        regex(pattern = super::super::_thread_retention::WINDOW_PATTERN),
        extend("default" = super::super::_thread_retention::OFF)
    )]
    pub(in crate::config) String,
);

/// The JSON Schema of the project layer for the developer's editor,
/// generated from the same schema [`check`](super::check) validates a
/// project layer with: a key only the global layer may hold is absent, and
/// every map admits exactly the keys validation admits.
pub fn editor_schema() -> serde_json::Value {
    layer_json_schema(LayerKind::Project)
}

/// JSON Schema of `layer` (`Global`, `Project`, or `Company`), generated from
/// the same schema tree [`check`](super::check) validates with.
pub fn layer_json_schema(layer: LayerKind) -> serde_json::Value {
    let mut schema = json_node(&schema(), layer).unwrap_or_else(|| json!({}));
    if let Some(object) = schema.as_object_mut() {
        let title = match layer {
            LayerKind::Global => "instrukt.yaml (global layer)",
            LayerKind::Project => "instrukt.yaml (project layer)",
            LayerKind::Company => "company.yaml (company home)",
        };
        let required = match layer {
            LayerKind::Company => json!(["schema_version", "company"]),
            _ => json!(["schema_version"]),
        };
        object.insert("required".to_owned(), required);
        let mut head = serde_json::Map::new();
        head.insert(
            "$schema".to_owned(),
            json!("https://json-schema.org/draft/2020-12/schema"),
        );
        head.insert("title".to_owned(), json!(title));
        head.extend(std::mem::take(object));
        *object = head;
    }
    match layer {
        LayerKind::Global => {
            schema["properties"]["modules"]["properties"]["history"]["default"] = json!(true);
            schema["properties"]["workflow"]["properties"]["irreversible_sign_off"]["default"] =
                json!(false);
            schema["properties"]["installation"]["properties"]["guest"]["default"] = json!(false);
            schema["properties"]["installation"]["properties"]["guest"]["description"] = json!(
                "True on a bootstrapped company guest VM so domains declaring `publish: host` stay excluded across `instrukt install`, `instrukt sync`, and self-update; false by default on host installations."
            );
            schema["properties"]["runner"]["properties"]["build_computer"]["default"] =
                json!(false);
            schema["properties"]["runner"]["properties"]["build_computer"]["description"] = json!(
                "True on a computer that runs todos of its developer's other computers; refused in a company's environment."
            );
        }
        LayerKind::Project => {
            schema["properties"]["modules"]["properties"]["todos"]["default"] = json!(true);
        }
        LayerKind::Company => {}
    }
    schema
}

/// Describe what `layer` can declare at optional dotted `path`, as JSON Schema
/// (`as_json = true`) or readable field documentation (`as_json = false`).
pub fn describe_schema(
    layer: LayerKind,
    path: Option<&str>,
    as_json: bool,
) -> Result<String, super::super::_error::ConfigError> {
    let root = layer_json_schema(layer);
    let mut current = &root;
    let mut walked = Vec::new();
    if let Some(path) = path {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err(super::super::_error::ConfigError::InvalidValue {
                key: "schema".into(),
                message: "path must be nonempty".into(),
            });
        }
        for segment in trimmed.split('.') {
            if let Some(next) = current.get("properties").and_then(|p| p.get(segment)) {
                current = next;
                walked.push(segment.to_owned());
            } else if let Some(next) = current
                .get("additionalProperties")
                .filter(|v| v.is_object())
            {
                current = next;
                walked.push(segment.to_owned());
            } else {
                let mut available: Vec<&str> = current
                    .get("properties")
                    .and_then(|p| p.as_object())
                    .map(|map| map.keys().map(String::as_str).collect())
                    .unwrap_or_default();
                available.sort_unstable();
                let scope = if walked.is_empty() {
                    layer.described().to_owned()
                } else {
                    format!("`{}` in {}", walked.join("."), layer.described())
                };
                let keys = if available.is_empty() {
                    "none".to_owned()
                } else {
                    available.join(", ")
                };
                return Err(super::super::_error::ConfigError::InvalidValue {
                    key: trimmed.to_owned(),
                    message: format!(
                        "`{segment}` cannot be declared under {scope}; declarable keys: {keys}"
                    ),
                });
            }
        }
    }
    if as_json {
        return serde_json::to_string_pretty(current).map_err(|error| {
            super::super::_error::ConfigError::InvalidValue {
                key: path.unwrap_or("").into(),
                message: error.to_string(),
            }
        });
    }
    let prefix = walked.join(".");
    let mut lines = Vec::new();
    render_schema_text(&prefix, current, false, &mut lines);
    Ok(lines.join("\n"))
}

fn render_schema_text(
    prefix: &str,
    schema: &serde_json::Value,
    required: bool,
    out: &mut Vec<String>,
) {
    let type_desc = schema_type_summary(schema);
    let req = if required { "required" } else { "optional" };
    let default = schema
        .get("default")
        .map(|d| format!(", default {d}"))
        .unwrap_or_default();
    // A description of several lines, such as a connector kind's setup with
    // its manifest, continues indented under the key it describes.
    let mut desc_lines = schema
        .get("description")
        .and_then(|d| d.as_str())
        .map(str::lines)
        .into_iter()
        .flatten();
    let desc = desc_lines
        .next()
        .map(|d| format!(" — {d}"))
        .unwrap_or_default();
    if !prefix.is_empty() {
        out.push(format!("{prefix} ({type_desc}, {req}{default}){desc}"));
        out.extend(desc_lines.map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("    {line}")
            }
        }));
    }
    render_object_properties(prefix, schema, out);
    if let Some(extra) = schema.get("additionalProperties").filter(|v| v.is_object()) {
        let child_path = if prefix.is_empty() {
            "<name>".to_owned()
        } else {
            format!("{prefix}.<name>")
        };
        render_schema_text(&child_path, extra, false, out);
    }
    if prefix
        .strip_prefix(super::super::_llm::LLM_KEY)
        .is_some_and(|rest| rest.starts_with('.'))
        && schema.get("type").and_then(|t| t.as_str()) == Some("array")
        && let Some(items) = schema.get("items")
    {
        render_object_properties(&format!("{prefix}.<index>"), items, out);
    }
    if let Some(variants) = schema
        .get("anyOf")
        .or_else(|| schema.get("oneOf"))
        .and_then(|v| v.as_array())
    {
        for variant in variants {
            if variant.get("properties").is_some() {
                render_schema_text(prefix, variant, required, out);
            }
        }
    }
}

fn render_object_properties(prefix: &str, schema: &serde_json::Value, out: &mut Vec<String>) {
    let req_list: Vec<&str> = schema
        .get("required")
        .and_then(|r| r.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let Some(props) = schema.get("properties").and_then(|p| p.as_object()) else {
        return;
    };
    let mut keys: Vec<&String> = props.keys().collect();
    keys.sort();
    for key in keys {
        let child_path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        render_schema_text(
            &child_path,
            &props[key],
            req_list.contains(&key.as_str()),
            out,
        );
    }
}

fn schema_type_summary(schema: &serde_json::Value) -> String {
    if let Some(values) = schema.get("enum").and_then(|e| e.as_array()) {
        let opts: Vec<String> = values
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            })
            .collect();
        return format!("one of: {}", opts.join(" | "));
    }
    if let Some(pattern) = schema.get("pattern").and_then(|p| p.as_str())
        && pattern.contains("\\$\\{")
    {
        return "${NAME} secret reference".to_owned();
    }
    if let Some(kind) = schema.get("type").and_then(|t| t.as_str()) {
        if kind == "array" {
            let item = schema
                .get("items")
                .map(schema_type_summary)
                .unwrap_or_else(|| "any".into());
            return format!("list of {item}");
        }
        return kind.to_owned();
    }
    if schema.get("anyOf").is_some() || schema.get("oneOf").is_some() {
        return "union".to_owned();
    }
    "value".to_owned()
}

/// `node` as JSON Schema for `layer`; `None` when the layer may hold none
/// of it.
fn json_node(node: &Node, layer: LayerKind) -> Option<serde_json::Value> {
    match node {
        Node::Leaf(Rule::ShippedAdapterInProject, _) if layer == LayerKind::Project => {
            Some(schema_for::<ShippedBlueprintEngine>())
        }
        Node::Leaf(rule, shape) => rule.admits(layer).then(|| json_shape(*shape, layer)),
        Node::Map { children, open } => {
            let properties: serde_json::Map<String, serde_json::Value> = children
                .iter()
                .filter_map(|(name, child)| Some(((*name).to_owned(), json_node(child, layer)?)))
                .collect();
            let open = open.as_deref().and_then(|open| json_node(open, layer));
            if properties.is_empty() && open.is_none() {
                return None;
            }
            Some(json!({
                "type": "object",
                "properties": properties,
                "additionalProperties": open.unwrap_or(json!(false)),
            }))
        }
    }
}

/// `schema` with `contract`, the key's contract the specification owning
/// it states, as its description.
fn described(mut schema: serde_json::Value, contract: &str) -> serde_json::Value {
    schema["description"] = json!(contract);
    schema
}

/// Pattern for an exact `${NAME}` protected secrets-file reference.
pub(in crate::config) const SECRET_REF_PATTERN: &str = r"^\$\{[A-Za-z_][A-Za-z0-9_]*\}$";

/// Standard non-blank JSON Schema pattern (`\S`).
pub(in crate::config) const NON_BLANK_PATTERN: &str = r"\S";

/// Generates an inline Draft 2020-12 JSON Schema subschema from a `schemars`
/// wire type, stripping root metadata (`$schema`, `title`), Rust integer
/// width formats, and `null` unions produced for `Option<T>`.
pub(in crate::config) fn schema_for<T: schemars::JsonSchema>() -> serde_json::Value {
    let mut settings = schemars::generate::SchemaSettings::draft2020_12();
    settings.inline_subschemas = true;
    let mut value = settings
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value();
    normalize_schemars(&mut value);
    value
}

fn normalize_schemars(value: &mut serde_json::Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    obj.remove("$schema");
    obj.remove("title");
    if obj
        .get("$defs")
        .and_then(|d| d.as_object())
        .is_some_and(serde_json::Map::is_empty)
    {
        obj.remove("$defs");
    }
    if obj.get("default").is_some_and(serde_json::Value::is_null) {
        obj.remove("default");
    }
    if let Some(format) = obj.get("format").and_then(serde_json::Value::as_str)
        && matches!(
            format,
            "uint"
                | "uint8"
                | "uint16"
                | "uint32"
                | "uint64"
                | "int"
                | "int8"
                | "int16"
                | "int32"
                | "int64"
        )
    {
        obj.remove("format");
    }
    if let Some(types) = obj.get("type").and_then(serde_json::Value::as_array) {
        let non_null: Vec<serde_json::Value> = types
            .iter()
            .filter(|t| t.as_str() != Some("null"))
            .cloned()
            .collect();
        if non_null.len() == 1 && types.len() == 2 {
            obj.insert("type".to_owned(), non_null[0].clone());
        }
    }
    if let Some(values) = obj
        .get_mut("enum")
        .and_then(serde_json::Value::as_array_mut)
    {
        values.retain(|v| !v.is_null());
    }
    if let Some(variants) = obj.get("anyOf").and_then(serde_json::Value::as_array)
        && variants.len() == 2
        && variants.iter().any(is_null_schema)
        && let Some(other) = variants.iter().find(|v| !is_null_schema(v)).cloned()
    {
        obj.remove("anyOf");
        let mut inner_val = other;
        normalize_schemars(&mut inner_val);
        if let serde_json::Value::Object(inner) = inner_val {
            for (k, v) in inner {
                obj.entry(k).or_insert(v);
            }
        }
    }
    if let Some(variants) = obj.get("oneOf").and_then(serde_json::Value::as_array)
        && !variants.is_empty()
        && let Some(values) = variants
            .iter()
            .map(|variant| {
                let map = variant.as_object()?;
                if map.get("type").and_then(serde_json::Value::as_str) != Some("string") {
                    return None;
                }
                map.get("const")
                    .and_then(serde_json::Value::as_str)
                    .map(|s| json!(s))
            })
            .collect::<Option<Vec<_>>>()
    {
        obj.remove("oneOf");
        obj.insert("type".to_owned(), json!("string"));
        obj.insert("enum".to_owned(), serde_json::Value::Array(values));
    }
    if let Some(props) = obj
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut)
    {
        for prop in props.values_mut() {
            normalize_schemars(prop);
        }
    }
    for key in ["additionalProperties", "items"] {
        if let Some(child) = obj.get_mut(key) {
            normalize_schemars(child);
        }
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(list) = obj.get_mut(key).and_then(serde_json::Value::as_array_mut) {
            for item in list {
                normalize_schemars(item);
            }
        }
    }
}

fn is_null_schema(value: &serde_json::Value) -> bool {
    value.as_object().is_some_and(|map| {
        map.len() == 1 && map.get("type").and_then(serde_json::Value::as_str) == Some("null")
    })
}

/// Applies the `${NAME}` secret-reference pattern and layer-specific storage
/// guidance to a `schemars::Schema` (usable via `#[schemars(transform = ...)]`).
pub(in crate::config) fn apply_secret_ref(schema: &mut schemars::Schema, layer: LayerKind) {
    let (file, command) = match layer {
        LayerKind::Company => (
            "the company home's secrets file",
            "instrukt secrets set <NAME> --company <name>",
        ),
        LayerKind::Global | LayerKind::Project => (
            "the machine's secrets file `~/.instrukt/secrets.env`",
            "instrukt secrets set <NAME>",
        ),
    };
    schema.insert("type".to_owned(), json!("string"));
    schema.insert("pattern".to_owned(), json!(SECRET_REF_PATTERN));
    if let Some(desc) = schema
        .get("description")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
    {
        schema.insert(
            "description".to_owned(),
            json!(format!(
                "{desc}; an exact ${{NAME}} reference into {file}, its value written with `{command}`"
            )),
        );
    }
}

/// `schemars` field transform for a machine-layer `${NAME}` secret reference.
pub(in crate::config) fn global_secret_field(schema: &mut schemars::Schema) {
    apply_secret_ref(schema, LayerKind::Global);
}

/// `schemars` field transform for a company-home `${NAME}` secret reference.
pub(in crate::config) fn company_secret_field(schema: &mut schemars::Schema) {
    apply_secret_ref(schema, LayerKind::Company);
}

fn json_shape(shape: Shape, layer: LayerKind) -> serde_json::Value {
    match shape {
        Shape::Runtimes => {
            // Each action is an optional, non-blank override, as validation
            // reads it: an omitted one keeps the shipped instruction.
            let properties: serde_json::Map<String, serde_json::Value> =
                super::super::_runtime::ACTIONS
                    .iter()
                    .map(|(name, contract)| {
                        let mut prop = schema_for::<String>();
                        prop["pattern"] = json!(NON_BLANK_PATTERN);
                        prop["description"] = json!(contract);
                        ((*name).to_owned(), prop)
                    })
                    .collect();
            json!({
                "type": "object",
                "additionalProperties": {
                    "type": "object",
                    "properties": properties,
                    "required": [],
                    "additionalProperties": false,
                    "description": "This machine's agent-action instructions for the named runtime; an action left out keeps the runtime's shipped instruction.",
                },
            })
        }
        Shape::Webhooks => super::super::_webhooks::editor_schema(layer),
        Shape::Members => super::super::_company::members_schema(),
        Shape::Timezone => super::super::_company::timezone_schema(),
        Shape::Procedures => super::super::_company::procedures_schema(),
        Shape::Email => super::super::_email::editor_schema(),
        Shape::EmailResponders => super::super::_email_responder::email_responders_schema(),
        Shape::Inboxes => super::super::_inboxes::inboxes_schema(),
        Shape::Helpdesk => super::super::_helpdesk::helpdesk_schema(),
        Shape::JailedRuntime => super::super::_jailed::jailed_runtime_schema(),
        Shape::Mcp => super::super::_mcp::mcp_json_schema(layer),
        Shape::McpClients => super::super::_mcp::mcp_clients_json_schema(),
        Shape::IngressUrl => schema_for::<IngressUrlWire>(),
        Shape::ConversationRoutes => super::super::_conversation_routes::editor_schema(),
        Shape::Connectors => super::super::_company::connectors_schema(),
        Shape::MachineId => schema_for::<MachineIdWire>(),
        Shape::Port => schema_for::<PortWire>(),
        Shape::Credential => schema_for::<String>(),
        Shape::NatsUrl => schema_for::<NatsUrlWire>(),
        Shape::NatsClusterUrl => described(
            schema_for::<NatsClusterUrlWire>(),
            "The shared cluster NATS server address: plain `nats://<host>:<port>` or explicit TLS-first `tls://<host>:<port>` (with certificate and hostname verification and no downgrade), without credentials, path, query, or fragment.",
        ),
        Shape::SchemaVersion => {
            let mut value = described(
                schema_for::<SchemaVersionWire>(),
                "The schema version this document is written in; `instrukt config init` writes \
                 the current one, an older one from the kind's baseline is converted, and one \
                 below that baseline or newer is refused.",
            );
            value["minimum"] = json!(layer.baseline_schema_version());
            value
        }
        Shape::CompanyName => described(
            schema_for::<String>(),
            "The company's identity on this computer: the name of its home folder \
             `~/.instrukt/companies/<name>/`, following the grammar of a project slug.",
        ),
        Shape::Profiles => described(
            schema_for::<Vec<String>>(),
            "The ordered profile names, declared in the machine's `agents.yaml`, that every \
             session in the company's home starts on in place of the machine-wide order; \
             an empty list is a finding, and without it the machine-wide order applies.",
        ),
        Shape::Slug | Shape::Domain | Shape::Str | Shape::Identity => schema_for::<String>(),
        Shape::Bool => schema_for::<bool>(),
        Shape::OwningOrganisation => described(
            schema_for::<String>(),
            "The login of the GitHub organisation that owns the company home repositories \
             this computer adds; adding a company is refused without one \
             (project/instrukt/spec/feature/configuration/company-homes, Generation).",
        ),
        Shape::CompanyRepository => {
            let mut value = described(
                schema_for::<bool>(),
                "On, declares the repository a company's: its documentation is the company's \
                 knowledge, read and rendered as a company's \
                 (project/instrukt/spec/feature/configuration/company-homes, The home). Off, it \
                 is a project like any other.",
            );
            value["default"] = json!(false);
            value
        }
        Shape::CompanyDisplayName => described(
            schema_for::<CompanyDisplayNameWire>(),
            "The name people write the company by: one line of text that is not blank. Valid \
             only beside `company_repository: true`; with a `project` of the form \
             `company-<key>` it declares the repository's company identity \
             (project/instrukt/spec/domain/configuration, The company identity).",
        ),
        Shape::Apps => schema_for::<BTreeMap<String, serde_json::Map<String, serde_json::Value>>>(),
        Shape::Board => schema_for::<BoardWire>(),
        Shape::OnOff => schema_for::<OnOff>(),

        Shape::Autostart => super::super::_autostart::json_schema(),
        Shape::BranchPrefixes => schema_for::<Vec<BranchPrefixWire>>(),
        Shape::StrList => schema_for::<Vec<String>>(),
        Shape::ModuleList => schema_for::<Vec<Module>>(),

        Shape::WatchList => schema_for::<Vec<WatchedRef>>(),
        Shape::Regenerable => schema_for::<Vec<RegenerableEntryWire>>(),
        Shape::RetentionWindow => described(
            schema_for::<RetentionWindowWire>(),
            &super::super::_thread_retention::window_contract(),
        ),
        Shape::SweepCadence => super::super::_sweep::json_schema(),
        Shape::DiskHeadroomFloor => super::super::_disk_headroom::json_schema(),
        Shape::MaxActiveTodos => super::super::_active_todos::json_schema(),
        Shape::Backup => super::super::_backup::json_schema(),
        Shape::Llm => super::super::_llm::json_schema(),
        Shape::Feedback => super::super::_feedback::json_schema(),
        Shape::ReleaseChannel => super::super::_channel::json_schema(),
        Shape::RunnerNotify => super::super::_notify::json_schema(),
        Shape::IngressTunnel => super::super::_tunnel::json_schema(),
    }
}
