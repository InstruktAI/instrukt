//! The three positions documentation lives in, and the two documents a
//! position may carry at its root: its `index.yaml` and its `schema.yaml`
//! (`docs/project/spec/domain/docs.md`, "Position", "Position index",
//! "Position schema").
//!
//! This module holds the shapes only: where a position sits in a
//! repository and what each root document may say, parsed strictly with
//! the keys its position allows. What an index selects for rendering, and
//! which sections a schema adds to a folder, is decided by their readers.

use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ids::{DomainName, SnippetId};
use crate::publication::CompressionScope;

/// The name `docs/system/` is addressed by wherever a domain name is
/// accepted.
pub const SYSTEM: &str = "system";

/// A position's index, at its root.
pub const INDEX_FILE: &str = "index.yaml";

/// A position's schema, at its root.
pub const SCHEMA_FILE: &str = "schema.yaml";

/// Names no folder below `docs/domain/` may carry: `system` and `project`
/// are positions of their own.
pub const RESERVED_DOMAIN_FOLDERS: [&str; 2] = [SYSTEM, "project"];

/// Whether `name` is reserved, so `docs/domain/<name>/` is refused.
pub fn is_reserved_domain_folder(name: &str) -> bool {
    RESERVED_DOMAIN_FOLDERS.contains(&name)
}

/// One of the three places a repository's documentation lives.
///
/// `Domain` never holds `system`: [`Position::of_domain`] maps that name
/// to [`Position::System`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Position {
    /// `docs/system/`: always on.
    System,
    /// `docs/domain/<x>/`: on demand.
    Domain(DomainName),
    /// `docs/project/`: the project's own.
    Project,
}

impl Position {
    /// The published position a domain name addresses.
    pub fn of_domain(domain: &DomainName) -> Self {
        if domain.as_str() == SYSTEM {
            Position::System
        } else {
            Position::Domain(domain.clone())
        }
    }

    /// The position's root, relative to the repository root, without a
    /// trailing `/`.
    pub fn dir(&self) -> String {
        match self {
            Position::System => format!("docs/{SYSTEM}"),
            Position::Domain(domain) => format!("docs/domain/{domain}"),
            Position::Project => "docs/project".to_owned(),
        }
    }

    /// The domain name a published position is addressed by; `None` for
    /// the project.
    pub fn domain(&self) -> Option<DomainName> {
        match self {
            Position::System => DomainName::parse(SYSTEM).ok(),
            Position::Domain(domain) => Some(domain.clone()),
            Position::Project => None,
        }
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/", self.dir())
    }
}

/// A syntactically valid provider name, independent of local configuration or
/// native instruction-loading support.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct AgentCli(String);

impl AgentCli {
    // JSON Schema uses ECMA regexes, whose `$` also matches before a final newline.
    pub const PATTERN: &str = r"^[a-zA-Z][a-zA-Z0-9_-]{0,63}$(?![\s\S])";

    /// Preserve the exact spelling; surrounding whitespace is invalid.
    pub fn named(name: &str) -> Option<Self> {
        let bytes = name.as_bytes();
        (matches!(bytes.len(), 1..=64)
            && bytes[0].is_ascii_alphabetic()
            && bytes
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
        .then(|| Self(name.to_owned()))
    }

    pub fn name(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for AgentCli {
    fn borrow(&self) -> &str {
        self.name()
    }
}

impl<'de> Deserialize<'de> for AgentCli {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ProviderName;
        impl serde::de::Visitor<'_> for ProviderName {
            type Value = AgentCli;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a provider name with 1–64 ASCII characters: a leading letter, then letters, digits, underscores or hyphens")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                AgentCli::named(value)
                    .ok_or_else(|| E::invalid_value(serde::de::Unexpected::Str(value), &self))
            }
        }
        deserializer.deserialize_any(ProviderName)
    }
}

impl JsonSchema for AgentCli {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "AgentCli".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "string", "pattern": Self::PATTERN, "minLength": 1, "maxLength": 64})
    }
}

/// `docs/system/index.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SystemIndex {
    #[serde(default)]
    pub compression: CompressionScope,
    /// Rendered in full, each with its closure; `system` ids only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expanded: Vec<SnippetId>,
    /// Rendered as one listing line each; `system` ids only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listed: Vec<SnippetId>,
    /// Snippets appended to one agent CLI's global file only.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<AgentCli, Vec<SnippetId>>,
}

/// Which installations publish a domain position (`docs/domain/<x>/index.yaml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DomainPublish {
    /// Publish on every installation (the default when omitted).
    #[default]
    All,
    /// Publish on host installations; exclude when global `installation.guest` is `true`.
    Host,
}

impl DomainPublish {
    /// Parses a `publish` setting value.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "all" => Some(Self::All),
            "host" => Some(Self::Host),
            _ => None,
        }
    }

    /// Whether this domain is restricted to host installations.
    pub fn is_host(self) -> bool {
        matches!(self, Self::Host)
    }
}

/// `docs/domain/<x>/index.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DomainIndex {
    #[serde(default)]
    pub compression: CompressionScope,
    /// The one line saying what the domain is about.
    // The editor schema requires it as text; parsing still reads an index
    // without one, which validation reports as `index-description-missing`.
    // Serde reads a missing `Option` as `None` without `default`, which the
    // schema's `required` needs absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(required)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expanded: Vec<SnippetId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listed: Vec<SnippetId>,
    /// The domain's independent skill selection input.
    #[serde(default = "default_skill")]
    pub skill: bool,
    /// Which installations publish this domain (`all` by default, or `host`).
    #[serde(default)]
    pub publish: DomainPublish,
}

fn default_skill() -> bool {
    true
}

impl Default for DomainIndex {
    fn default() -> Self {
        Self {
            compression: CompressionScope::default(),
            description: None,
            expanded: Vec::new(),
            listed: Vec::new(),
            skill: default_skill(),
            publish: DomainPublish::default(),
        }
    }
}

/// `docs/project/index.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectIndex {
    #[serde(default)]
    pub compression: CompressionScope,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expanded: Vec<SnippetId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listed: Vec<SnippetId>,
}

/// The JSON Schemas of the three `index.yaml` documents for the developer's
/// editor, each generated from the type [`PositionIndex::parse`] reads that
/// position's index with, so the editor admits exactly the keys parsing
/// admits.
impl SystemIndex {
    pub fn editor_schema() -> serde_json::Value {
        schemars::schema_for!(SystemIndex).to_value()
    }
}

impl DomainIndex {
    pub fn editor_schema() -> serde_json::Value {
        schemars::schema_for!(DomainIndex).to_value()
    }
}

impl ProjectIndex {
    pub fn editor_schema() -> serde_json::Value {
        schemars::schema_for!(ProjectIndex).to_value()
    }
}

/// A position's `index.yaml`, read with the keys its position allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PositionIndex {
    System(SystemIndex),
    Domain(DomainIndex),
    Project(ProjectIndex),
}

impl PositionIndex {
    /// The compression policy supplied by publication for this position.
    pub fn compression(&self) -> CompressionScope {
        match self {
            Self::System(index) => index.compression,
            Self::Domain(index) => index.compression,
            Self::Project(index) => index.compression,
        }
    }

    /// Parses the `index.yaml` of `position`. A key the position does not
    /// allow, a value of the wrong shape, a malformed id or a malformed
    /// provider name is an error. A file holding no document
    /// (empty, or comments only) is an index that selects nothing.
    pub fn parse(position: &Position, text: &str) -> Result<Self, serde_yaml_ng::Error> {
        Ok(match position {
            Position::System => PositionIndex::System(document(text)?),
            Position::Domain(_) => PositionIndex::Domain(DomainIndex::parse(text)?),
            Position::Project => PositionIndex::Project(document(text)?),
        })
    }

    /// The ids rendered in full.
    pub fn expanded(&self) -> &[SnippetId] {
        match self {
            PositionIndex::System(index) => &index.expanded,
            PositionIndex::Domain(index) => &index.expanded,
            PositionIndex::Project(index) => &index.expanded,
        }
    }

    /// The ids rendered as one listing line each.
    pub fn listed(&self) -> &[SnippetId] {
        match self {
            PositionIndex::System(index) => &index.listed,
            PositionIndex::Domain(index) => &index.listed,
            PositionIndex::Project(index) => &index.listed,
        }
    }
}

impl DomainIndex {
    /// Parses a domain's `index.yaml`, as [`PositionIndex::parse`] parses
    /// the index of a domain position.
    pub fn parse(text: &str) -> Result<Self, serde_yaml_ng::Error> {
        document(text)
    }
}

/// The H2 sections one folder path of a position schema adds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FolderSections {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub optional: Vec<String>,
}

/// A position's `schema.yaml`: per folder path relative to the position
/// root (`spec/feature`), the sections it adds for the snippets under it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct PositionSchema {
    pub folders: BTreeMap<String, FolderSections>,
}

impl PositionSchema {
    /// Parses a `schema.yaml`. A folder carrying a key other than
    /// `required` and `optional`, or a value of the wrong shape, is an
    /// error. A file holding no document is a schema that adds nothing.
    pub fn parse(text: &str) -> Result<Self, serde_yaml_ng::Error> {
        document(text)
    }

    /// The JSON Schema of a `schema.yaml` for the developer's editor,
    /// generated from the type [`PositionSchema::parse`] reads it with.
    pub fn editor_schema() -> serde_json::Value {
        schemars::schema_for!(PositionSchema).to_value()
    }
}

/// Parses one YAML document; a text holding none is the default value.
fn document<T: Default + for<'de> Deserialize<'de>>(text: &str) -> Result<T, serde_yaml_ng::Error> {
    Ok(serde_yaml_ng::from_str::<Option<T>>(text)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> SnippetId {
        SnippetId::parse(text).unwrap()
    }

    fn domain(name: &str) -> DomainName {
        DomainName::parse(name).unwrap()
    }

    #[test]
    fn a_domain_name_addresses_its_position() {
        assert_eq!(Position::of_domain(&domain("system")), Position::System);
        assert_eq!(
            Position::of_domain(&domain("general")),
            Position::Domain(domain("general"))
        );
        assert_eq!(
            Position::of_domain(&domain("sdlc")),
            Position::Domain(domain("sdlc"))
        );
    }

    #[test]
    fn each_position_has_its_root() {
        assert_eq!(Position::System.dir(), "docs/system");
        assert_eq!(
            Position::Domain(domain("general")).dir(),
            "docs/domain/general"
        );
        assert_eq!(Position::Domain(domain("sdlc")).dir(), "docs/domain/sdlc");
        assert_eq!(Position::Project.dir(), "docs/project");
    }

    #[test]
    fn system_and_project_are_reserved_domain_folders() {
        for name in ["system", "project"] {
            assert!(is_reserved_domain_folder(name), "{name}");
        }
        assert!(!is_reserved_domain_folder("general"));
        assert!(!is_reserved_domain_folder("sdlc"));
    }

    #[test]
    fn the_system_index_reads_its_three_keys() {
        let text = "expanded: [system/policy/a]\nlisted: [sdlc/policy/b]\n\
                    agents:\n  claude: [system/policy/agents/claude]\n";
        let PositionIndex::System(index) = PositionIndex::parse(&Position::System, text).unwrap()
        else {
            panic!("a system index");
        };
        assert_eq!(index.expanded, [id("system/policy/a")]);
        assert_eq!(index.listed, [id("sdlc/policy/b")]);
        assert_eq!(
            index.agents,
            BTreeMap::from([(
                AgentCli::named("claude").unwrap(),
                vec![id("system/policy/agents/claude")]
            )])
        );
    }

    #[test]
    fn a_domain_index_reads_its_description() {
        let index =
            PositionIndex::parse(&Position::Domain(domain("sdlc")), "description: Code\n").unwrap();
        assert_eq!(
            index,
            PositionIndex::Domain(DomainIndex {
                description: Some("Code".to_owned()),
                ..DomainIndex::default()
            })
        );
    }

    #[test]
    fn each_position_refuses_the_keys_it_does_not_allow() {
        let sdlc = Position::Domain(domain("sdlc"));
        for (position, text) in [
            (&sdlc, "agents: {}\n"),
            (&Position::Project, "agents: {}\n"),
            (&Position::Project, "description: x\n"),
            (&Position::System, "description: x\n"),
            (&Position::System, "bundles: []\n"),
        ] {
            assert!(
                PositionIndex::parse(position, text).is_err(),
                "{position} {text}"
            );
        }
    }

    #[test]
    fn provider_names_are_validated_without_a_membership_list() {
        for name in [
            "cursor",
            "claudeAgent",
            "acpRegistry",
            "gemini",
            "Future_42",
            "a",
        ] {
            let text = format!("agents:\n  {name}: []\n");
            let index = PositionIndex::parse(&Position::System, &text).unwrap();
            let PositionIndex::System(index) = index else {
                panic!("system")
            };
            let round_trip = serde_yaml_ng::to_string(&index).unwrap();
            assert_eq!(
                PositionIndex::parse(&Position::System, &round_trip).unwrap(),
                PositionIndex::System(index)
            );
        }
        for name in ["", " cursor", "cursor ", "1agent", "a.b", "a/b", "a\n", "é"] {
            assert!(AgentCli::named(name).is_none(), "{name}");
        }
        assert!(AgentCli::named(&"a".repeat(64)).is_some());
        assert!(AgentCli::named(&"a".repeat(65)).is_none());
        for key in ["true", "null", "[a]", "' cursor'", "'cursor '"] {
            assert!(
                PositionIndex::parse(&Position::System, &format!("agents:\n  {key}: []\n"))
                    .is_err()
            );
        }
    }

    #[test]
    fn an_index_with_no_document_selects_nothing() {
        let index = PositionIndex::parse(&Position::Project, "# a modeline only\n").unwrap();
        assert!(index.expanded().is_empty() && index.listed().is_empty());
    }

    /// The keys a JSON Schema object admits, and whether it admits others.
    fn keys(schema: &serde_json::Value) -> (Vec<String>, bool) {
        let names = schema["properties"]
            .as_object()
            .map(|properties| properties.keys().cloned().collect())
            .unwrap_or_default();
        (
            names,
            schema["additionalProperties"] != serde_json::Value::Bool(false),
        )
    }

    #[test]
    fn a_domain_index_parses_publish_scope_and_defaults_to_all() {
        let default_index =
            PositionIndex::parse(&Position::Domain(domain("sdlc")), "description: Code\n").unwrap();
        assert_eq!(
            default_index,
            PositionIndex::Domain(DomainIndex {
                description: Some("Code".to_owned()),
                publish: DomainPublish::All,
                ..DomainIndex::default()
            })
        );
        let host_index = PositionIndex::parse(
            &Position::Domain(domain("ops")),
            "description: Host ops\npublish: host\n",
        )
        .unwrap();
        assert_eq!(
            host_index,
            PositionIndex::Domain(DomainIndex {
                description: Some("Host ops".to_owned()),
                publish: DomainPublish::Host,
                ..DomainIndex::default()
            })
        );
        assert!(
            PositionIndex::parse(
                &Position::Domain(domain("ops")),
                "description: Host ops\npublish: guest\n",
            )
            .is_err()
        );
        assert!(PositionIndex::parse(&Position::System, "publish: host\n").is_err());
        assert!(PositionIndex::parse(&Position::Project, "publish: host\n").is_err());
    }

    #[test]
    fn each_position_index_schema_admits_exactly_its_keys() {
        for (schema, wanted) in [
            (
                SystemIndex::editor_schema(),
                vec!["agents", "compression", "expanded", "listed"],
            ),
            (
                DomainIndex::editor_schema(),
                vec![
                    "compression",
                    "description",
                    "expanded",
                    "listed",
                    "publish",
                    "skill",
                ],
            ),
            (
                ProjectIndex::editor_schema(),
                vec!["compression", "expanded", "listed"],
            ),
        ] {
            let (mut names, open) = keys(&schema);
            names.sort();
            assert_eq!(names, wanted);
            assert!(!open, "{wanted:?} admits no other key");
        }
    }

    #[test]
    fn the_domain_index_schema_requires_its_description_as_text() {
        let schema = DomainIndex::editor_schema();
        assert_eq!(schema["required"], serde_json::json!(["description"]));
        assert_eq!(schema["properties"]["description"]["type"], "string");
        // Parsing still reads an index without one; validation reports it.
        assert!(
            PositionIndex::parse(
                &Position::of_domain(&DomainName::parse("sdlc").unwrap()),
                "expanded: []\n"
            )
            .is_ok()
        );
    }

    #[test]
    fn the_system_index_schema_constrains_open_provider_names() {
        let schema = SystemIndex::editor_schema();
        let agents = &schema["properties"]["agents"];
        assert_eq!(agents["additionalProperties"], false);
        assert_eq!(
            agents["patternProperties"][AgentCli::PATTERN]["type"],
            "array"
        );
    }

    #[test]
    fn a_schema_folder_schema_admits_required_and_optional_only() {
        let schema = PositionSchema::editor_schema();
        let folder = &schema["additionalProperties"];
        let folder = match folder.get("$ref").and_then(serde_json::Value::as_str) {
            Some(reference) => &schema["$defs"][reference.trim_start_matches("#/$defs/")],
            None => folder,
        };
        let (mut names, open) = keys(folder);
        names.sort();
        assert_eq!(names, ["optional", "required"]);
        assert!(!open);
    }

    #[test]
    fn a_schema_adds_sections_per_folder() {
        let schema = PositionSchema::parse(
            "spec/feature:\n  required: [Use cases]\nspec/domain:\n  optional: [Notes]\n",
        )
        .unwrap();
        assert_eq!(
            schema.folders["spec/feature"].required,
            ["Use cases".to_owned()]
        );
        assert_eq!(schema.folders["spec/domain"].optional, ["Notes".to_owned()]);
    }

    #[test]
    fn a_schema_folder_refuses_keys_other_than_required_and_optional() {
        assert!(PositionSchema::parse("spec/feature:\n  dropped: [What it is]\n").is_err());
    }
}
