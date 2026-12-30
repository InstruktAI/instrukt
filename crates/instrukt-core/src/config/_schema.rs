//! The `instrukt.yaml` schema: which key may live in which layer, each
//! value's shape, and the defaults reads answer when a key is unset.

use serde_yaml_ng::{Mapping, Value};

use super::_error::FindingKind;
use super::_interpolate::{join, key_text, mask_references};
use super::_module::Module;
use crate::ids::{DomainName, ProjectSlug};

mod _json;

pub(super) use _json::{
    BoardWire, BranchPrefixWire, CompanyDisplayNameWire, IngressUrlWire, MachineIdWire,
    NON_BLANK_PATTERN, NatsClusterUrlWire, NatsUrlWire, OnOff, PortWire, RegenerableEntryWire,
    RetentionWindowWire, SECRET_REF_PATTERN, SchemaVersionWire, ShippedBlueprintEngine,
    apply_secret_ref, company_secret_field, global_secret_field, schema_for,
};
pub use _json::{describe_schema, editor_schema, layer_json_schema};

/// The schema version of the global layer (`~/.instrukt/instrukt.yaml`)
/// this instrukt writes. The first is 1.
pub const GLOBAL_SCHEMA_VERSION: u64 = 19;

/// The schema version of a project layer (`instrukt.yaml` at a repository
/// root) this instrukt writes. The first is 1.
pub const PROJECT_SCHEMA_VERSION: u64 = 9;

/// The schema version of a company home's committed document
/// (`company.yaml`) this instrukt writes. The first is 1.
pub const COMPANY_SCHEMA_VERSION: u64 = 12;

pub(super) const DEFAULT_DEPENDENCY_BRANCH_PREFIX: &str = "renovate/";

/// The `blueprint.engine` values that name a shipped adapter: the only
/// values a project layer may give it. Any other value is a command, which
/// only the global layer may configure — a cloned repository does not
/// decide what runs on a machine.
pub const SHIPPED_BLUEPRINT_ENGINES: [&str; 1] = ["graphify"];

/// The default `github.api_url`.
pub(crate) const DEFAULT_GITHUB_API_URL: &str = "https://api.github.com";

/// One kind of configuration document: the two layers, and a company
/// home's own document beside them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    /// `~/.instrukt/instrukt.yaml`: the machine.
    Global,
    /// `instrukt.yaml` at a repository root: the project.
    Project,
    /// `~/.instrukt/companies/<name>/company.yaml`: a company home's own
    /// document, read on its own and combined with no layer.
    Company,
}

impl LayerKind {
    /// The schema version of this kind of document this instrukt writes:
    /// each kind versions its own shape, so a change to one raises only its
    /// own (`project/instrukt/spec/feature/configuration/layered-configuration`).
    pub fn current_schema_version(self) -> u64 {
        match self {
            LayerKind::Global => GLOBAL_SCHEMA_VERSION,
            LayerKind::Project => PROJECT_SCHEMA_VERSION,
            LayerKind::Company => COMPANY_SCHEMA_VERSION,
        }
    }

    /// The oldest schema version of this kind of document this instrukt
    /// brings forward; an older one is refused.
    pub fn baseline_schema_version(self) -> u64 {
        match self {
            LayerKind::Global => 17,
            LayerKind::Project => 8,
            LayerKind::Company => 7,
        }
    }

    /// The document as a finding names it.
    fn described(self) -> &'static str {
        match self {
            LayerKind::Global => "the global layer",
            LayerKind::Project => "the project layer",
            LayerKind::Company => "a company home",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Rule {
    /// Every document (`schema_version`).
    Every,
    GlobalOnly,
    ProjectOnly,
    /// The global and the project layer, the project overriding.
    Both,
    /// Both layers may name a shipped adapter; the command form is global
    /// only (`blueprint.engine`).
    ShippedAdapterInProject,
    /// A project layer or a company home (`webhooks`).
    ProjectOrCompany,
    /// A company home only (`company`).
    CompanyOnly,
    /// The global layer or a company home (`mcp`).
    GlobalOrCompany,
}

impl Rule {
    fn permits(self, layer: LayerKind, value: &Value) -> bool {
        match (self, layer) {
            (Rule::ShippedAdapterInProject, LayerKind::Project) => {
                value.as_str().is_some_and(|name| {
                    serde_yaml_ng::from_value::<ShippedBlueprintEngine>(Value::String(
                        name.trim().to_owned(),
                    ))
                    .is_ok()
                })
            }
            _ => self.admits(layer),
        }
    }

    /// Whether `layer` may hold the key at all, whatever its value.
    fn admits(self, layer: LayerKind) -> bool {
        matches!(
            (self, layer),
            (Rule::Every, _)
                | (
                    Rule::Both
                        | Rule::GlobalOnly
                        | Rule::ShippedAdapterInProject
                        | Rule::GlobalOrCompany,
                    LayerKind::Global
                )
                | (
                    Rule::Both
                        | Rule::ProjectOnly
                        | Rule::ProjectOrCompany
                        | Rule::ShippedAdapterInProject,
                    LayerKind::Project
                )
                | (
                    Rule::ProjectOrCompany | Rule::CompanyOnly | Rule::GlobalOrCompany,
                    LayerKind::Company
                )
        )
    }

    /// Where the key may live, as a finding names it.
    fn places(self) -> &'static str {
        match self {
            Rule::Every => "every document",
            Rule::GlobalOnly | Rule::ShippedAdapterInProject => "global layer only",
            Rule::ProjectOnly => "project layer only",
            Rule::Both => "global or project layer only",
            Rule::ProjectOrCompany => "project layer or company home only",
            Rule::CompanyOnly => "company home only",
            Rule::GlobalOrCompany => "global layer or company home only",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Shape {
    /// `schema_version`: a positive integer with that key's contract.
    SchemaVersion,
    /// `nats.local.url`: a local NATS client address.
    NatsUrl,
    /// `nats.cluster.url`: a NATS address with a host and a port.
    NatsClusterUrl,
    Webhooks,
    Members,
    Connectors,
    Timezone,
    Procedures,
    Email,
    EmailResponders,
    Helpdesk,
    JailedRuntime,
    Mcp,
    McpClients,
    IngressUrl,
    ConversationRoutes,
    Runtimes,
    MachineId,
    Port,
    Credential,
    Slug,
    /// `company`: a [`Shape::Slug`] naming the company home's folder.
    CompanyName,
    Domain,
    Bool,
    /// `github.org`: a [`Shape::Str`] with that key's contract.
    OwningOrganisation,
    /// `company_repository`: a [`Shape::Bool`] with that key's contract.
    CompanyRepository,
    /// `company_name`: the one line people write the company by.
    CompanyDisplayName,
    /// `false`, or a GitHub project `<owner>/<number>` (`board`).
    Board,
    Apps,
    Str,
    OnOff,
    Autostart,
    WatchList,
    StrList,
    /// `profiles`: a [`Shape::StrList`] of the machine's profile names.
    Profiles,
    BranchPrefixes,
    ModuleList,
    Identity,
    /// Paths inside a checkout (`regenerable`).
    Regenerable,
    /// `off` or a retention window (`runner.purge_finished_after`).
    RetentionWindow,
    /// Safety-sweep cadence (`runner.sweep`), parsed by `_sweep::parse`.
    SweepCadence,
    /// Minimum available disk headroom floor in GiB (`runner.disk_headroom_floor`).
    DiskHeadroomFloor,
    /// Limit on a project's todos worked on at once (`runner.max_active_todos`).
    MaxActiveTodos,
    /// Machine-wide encrypted home backup (`backup`).
    Backup,
    /// Purpose-scoped capability-free LLM endpoints (`llm`).
    Llm,
    /// Machine-global product feedback opt-ins (`feedback`).
    Feedback,
    /// Machine release channel (`channel`: `stable` | `edge`).
    ReleaseChannel,
    /// Anomaly and standing-wait notification route (`runner.notify`).
    RunnerNotify,
    /// Outbound-only Cloudflare Tunnel settings (`ingress.tunnel`).
    IngressTunnel,
}

enum Node {
    Leaf(Rule, Shape),
    Map {
        children: Vec<(&'static str, Node)>,
        /// The schema of keys not named in `children` (`agents.<name>`).
        open: Option<Box<Node>>,
    },
}

fn map(children: Vec<(&'static str, Node)>) -> Node {
    Node::Map {
        children,
        open: None,
    }
}

fn schema() -> Node {
    use Node::Leaf;
    use Rule::{Both, GlobalOnly, ProjectOnly, ShippedAdapterInProject};
    map(vec![
        ("schema_version", Leaf(Rule::Every, Shape::SchemaVersion)),
        ("project", Leaf(ProjectOnly, Shape::Slug)),
        ("company", Leaf(Rule::CompanyOnly, Shape::CompanyName)),
        // Later company-home keys: refused until this instrukt supports them.
        ("members", Leaf(Rule::CompanyOnly, Shape::Members)),
        ("connectors", Leaf(Rule::CompanyOnly, Shape::Connectors)),
        ("timezone", Leaf(Rule::CompanyOnly, Shape::Timezone)),
        ("procedures", Leaf(Rule::CompanyOnly, Shape::Procedures)),
        (
            super::_email::EMAIL_KEY,
            Leaf(Rule::CompanyOnly, Shape::Email),
        ),
        (
            super::_email_responder::EMAIL_RESPONDERS_KEY,
            Leaf(Rule::CompanyOnly, Shape::EmailResponders),
        ),
        (
            super::_jailed::JAILED_RUNTIME_KEY,
            Leaf(Rule::CompanyOnly, Shape::JailedRuntime),
        ),
        (
            super::_helpdesk::HELPDESK_KEY,
            Leaf(Rule::CompanyOnly, Shape::Helpdesk),
        ),
        ("profiles", Leaf(Rule::CompanyOnly, Shape::Profiles)),
        ("mcp", Leaf(Rule::GlobalOrCompany, Shape::Mcp)),
        ("mcp_clients", Leaf(GlobalOnly, Shape::McpClients)),
        ("requires", Leaf(ProjectOnly, Shape::ModuleList)),
        ("board", Leaf(ProjectOnly, Shape::Board)),
        (
            "github",
            map(vec![
                ("approvers", Leaf(ProjectOnly, Shape::StrList)),
                ("repository", Leaf(ProjectOnly, Shape::Str)),
                ("api_url", Leaf(GlobalOnly, Shape::Str)),
                ("apps", Leaf(GlobalOnly, Shape::Apps)),
                ("project_app", Leaf(GlobalOnly, Shape::Str)),
                ("org", Leaf(GlobalOnly, Shape::OwningOrganisation)),
            ]),
        ),
        (
            "installation",
            map(vec![("guest", Leaf(GlobalOnly, Shape::Bool))]),
        ),
        (
            "workflow",
            map(vec![
                ("domain", Leaf(ProjectOnly, Shape::Domain)),
                ("irreversible_sign_off", Leaf(Both, Shape::Bool)),
            ]),
        ),
        (
            "modules",
            map(vec![
                (Module::Todos.key(), Leaf(ProjectOnly, Shape::Bool)),
                (Module::History.key(), Leaf(GlobalOnly, Shape::Bool)),
            ]),
        ),
        (
            "events",
            map(vec![("watch", Leaf(ProjectOnly, Shape::WatchList))]),
        ),
        (
            super::_nats::NATS_KEY,
            map(vec![
                (
                    "local",
                    map(vec![
                        ("url", Leaf(GlobalOnly, Shape::NatsUrl)),
                        ("owned", Leaf(GlobalOnly, Shape::Bool)),
                    ]),
                ),
                ("seed", Leaf(GlobalOnly, Shape::Credential)),
                (
                    "cluster",
                    map(vec![("url", Leaf(GlobalOnly, Shape::NatsClusterUrl))]),
                ),
            ]),
        ),
        ("webhooks", Leaf(Rule::ProjectOrCompany, Shape::Webhooks)),
        ("runtimes", Leaf(GlobalOnly, Shape::Runtimes)),
        (
            "ingress",
            map(vec![
                ("computer", Leaf(GlobalOnly, Shape::MachineId)),
                ("port", Leaf(GlobalOnly, Shape::Port)),
                ("reactions", Leaf(GlobalOnly, Shape::MachineId)),
                ("url", Leaf(GlobalOnly, Shape::IngressUrl)),
                ("conversations", Leaf(GlobalOnly, Shape::ConversationRoutes)),
                ("tunnel", Leaf(GlobalOnly, Shape::IngressTunnel)),
            ]),
        ),
        (
            "ci",
            map(vec![(
                "dependency_branch_prefixes",
                Leaf(ProjectOnly, Shape::BranchPrefixes),
            )]),
        ),
        (
            "review",
            map(vec![
                ("automatic", Leaf(ProjectOnly, Shape::Bool)),
                ("owner_approval", Leaf(ProjectOnly, Shape::Bool)),
                ("contributor_intake", Leaf(ProjectOnly, Shape::Bool)),
            ]),
        ),
        (
            "company_repository",
            Leaf(ProjectOnly, Shape::CompanyRepository),
        ),
        (
            super::_identity::COMPANY_NAME_KEY,
            Leaf(ProjectOnly, Shape::CompanyDisplayName),
        ),
        (
            super::_regenerable::REGENERABLE_KEY,
            Leaf(ProjectOnly, Shape::Regenerable),
        ),
        ("ticks", Leaf(GlobalOnly, Shape::OnOff)),
        (
            super::_channel::CHANNEL_KEY,
            Leaf(GlobalOnly, Shape::ReleaseChannel),
        ),
        (super::_backup::BACKUP_KEY, Leaf(GlobalOnly, Shape::Backup)),
        (super::_llm::LLM_KEY, Leaf(GlobalOnly, Shape::Llm)),
        (
            super::_feedback::FEEDBACK_KEY,
            Leaf(GlobalOnly, Shape::Feedback),
        ),
        (
            "blueprint",
            map(vec![("engine", Leaf(ShippedAdapterInProject, Shape::Str))]),
        ),
        (
            "runner",
            map(vec![
                ("notify", Leaf(GlobalOnly, Shape::RunnerNotify)),
                ("runtime", Leaf(GlobalOnly, Shape::Str)),
                ("autostart", Leaf(Both, Shape::Autostart)),
                (
                    "purge_finished_after",
                    Leaf(GlobalOnly, Shape::RetentionWindow),
                ),
                ("sweep", Leaf(GlobalOnly, Shape::SweepCadence)),
                (
                    "disk_headroom_floor",
                    Leaf(GlobalOnly, Shape::DiskHeadroomFloor),
                ),
                ("max_active_todos", Leaf(Both, Shape::MaxActiveTodos)),
                ("build_computer", Leaf(GlobalOnly, Shape::Bool)),
            ]),
        ),
        (
            "agents",
            Node::Map {
                children: vec![],
                open: Some(Box::new(map(vec![(
                    "git_author",
                    Leaf(GlobalOnly, Shape::Identity),
                )]))),
            },
        ),
    ])
}

/// A finding before it is attached to its document: the dotted key, the
/// rule it breaks and a message for the reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyFinding {
    pub(crate) key: String,
    pub(crate) kind: FindingKind,
    pub(crate) message: String,
    pub(crate) door: super::_error::FindingDoor,
}

impl KeyFinding {
    pub(crate) fn new(key: &str, kind: FindingKind, message: impl Into<String>) -> Self {
        Self {
            key: key.to_owned(),
            kind,
            message: message.into(),
            door: super::_error::FindingDoor::ConfigValidate,
        }
    }

    pub(crate) fn with_door(mut self, door: super::_error::FindingDoor) -> Self {
        self.door = door;
        self
    }

    pub(crate) fn into_finding(self, document: std::path::PathBuf) -> super::_error::Finding {
        super::_error::Finding {
            document,
            key: self.key,
            kind: self.kind,
            message: self.message,
            door: self.door,
        }
    }
}

/// The structural findings of a layer document: keys in a layer that does
/// not permit them, unknown keys, values of the wrong shape and a missing
/// `schema_version`.
pub(crate) fn check(doc: &Value, layer: LayerKind) -> Vec<KeyFinding> {
    let mut findings = Vec::new();
    let Some(mapping) = doc.as_mapping() else {
        findings.push(KeyFinding::new(
            "",
            FindingKind::InvalidValue,
            "the document is not a mapping",
        ));
        return findings;
    };
    if !mapping.contains_key("schema_version") {
        findings.push(KeyFinding::new(
            "schema_version",
            FindingKind::Missing,
            "missing",
        ));
    }
    check_node(&schema(), doc, "", layer, &mut findings);
    findings
}

fn check_node(node: &Node, value: &Value, path: &str, layer: LayerKind, out: &mut Vec<KeyFinding>) {
    match node {
        Node::Leaf(Rule::ShippedAdapterInProject, shape) => {
            if Rule::ShippedAdapterInProject.permits(layer, value) || !value.is_string() {
                check_shape(*shape, value, path, layer, out);
            } else {
                out.push(KeyFinding::new(
                    path,
                    FindingKind::NotPermittedInLayer,
                    format!(
                        "a command is not permitted in the project layer (global layer only); \
                         a project may only name a shipped adapter ({})",
                        SHIPPED_BLUEPRINT_ENGINES.join(", ")
                    ),
                ));
            }
        }
        Node::Leaf(rule, shape) => {
            if rule.permits(layer, value) {
                check_shape(*shape, value, path, layer, out);
            } else {
                out.push(KeyFinding::new(
                    path,
                    FindingKind::NotPermittedInLayer,
                    format!("not permitted in {} ({})", layer.described(), rule.places()),
                ));
            }
        }
        Node::Map { children, open } => {
            let Some(mapping) = value.as_mapping() else {
                out.push(KeyFinding::new(
                    path,
                    FindingKind::InvalidValue,
                    "expected a mapping",
                ));
                return;
            };
            for (key, child) in mapping {
                let Some(name) = key.as_str() else {
                    out.push(KeyFinding::new(
                        &join(path, &key_text(key)),
                        FindingKind::InvalidValue,
                        "keys must be strings",
                    ));
                    continue;
                };
                let child_path = join(path, name);
                match child_schema(children, open.as_deref(), name) {
                    Some(schema) => check_node(schema, child, &child_path, layer, out),
                    None => out.push(KeyFinding::new(
                        &child_path,
                        FindingKind::UnknownKey,
                        "unknown key",
                    )),
                }
            }
        }
    }
}

fn child_schema<'a>(
    children: &'a [(&'static str, Node)],
    open: Option<&'a Node>,
    name: &str,
) -> Option<&'a Node> {
    children
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, node)| node)
        .or(open)
}

/// The shape of one field of a record (a runtime entry, a watched ref, an
/// action declaration, a published domain) or of a simple leaf.
#[derive(Debug, Clone, Copy)]
enum Field {
    Str,
    NonEmptyStr,
    Bool,
    Domain,
}

fn check_shape(
    shape: Shape,
    value: &Value,
    path: &str,
    layer: LayerKind,
    out: &mut Vec<KeyFinding>,
) {
    let invalid = |message: &str| KeyFinding::new(path, FindingKind::InvalidValue, message);
    match shape {
        Shape::Runtimes => match value.as_mapping() {
            Some(entries) => {
                let fields: Vec<_> = super::_runtime::ACTIONS
                    .iter()
                    .map(|(name, _)| (*name, Field::NonEmptyStr))
                    .collect();
                for (name, entry) in entries {
                    check_record(entry, &join(path, &key_text(name)), &[], &fields, out);
                }
            }
            None => out.push(invalid(
                "expected a mapping of runtime names to agent-action values",
            )),
        },
        Shape::Webhooks => {
            if let Err(error) = super::_webhooks::parse(Some(value)) {
                out.push(invalid(&error.to_string()));
            }
        }
        Shape::Members => super::_company::check_members(value, path, out),
        Shape::Connectors => super::_company::check_connectors(value, path, out),
        Shape::Timezone => super::_company::check_timezone(value, path, out),
        Shape::Procedures => super::_company::check_procedures(value, path, out),
        Shape::Email => super::_email::check(value, path, out),
        Shape::EmailResponders => super::_email_responder::check_email_responders(value, path, out),
        Shape::Helpdesk => super::_helpdesk::check_helpdesk(value, path, out),
        Shape::JailedRuntime => super::_jailed::check_jailed_runtime(value, path, out),
        Shape::Mcp => super::_mcp::check(value, path, layer, out),
        Shape::McpClients => super::_mcp::check_clients(value, path, out),
        Shape::IngressUrl => {
            if !serde_yaml_ng::from_value::<IngressUrlWire>(value.clone())
                .is_ok_and(|wire| super::_webhooks::ingress_url_admitted(&wire.0))
            {
                out.push(invalid(
                    "expected an absolute https address (or loopback http address) without credentials, query or fragment",
                ));
            }
        }
        Shape::ConversationRoutes => {
            super::_conversation_routes::check_structure(value, path, out);
        }
        Shape::MachineId => {
            if serde_yaml_ng::from_value::<MachineIdWire>(value.clone())
                .ok()
                .and_then(|wire| crate::machine::MachineId::parse(&wire.0))
                .is_none()
            {
                out.push(invalid("expected an existing stable machine ID"));
            }
        }
        Shape::Port => {
            if !serde_yaml_ng::from_value::<PortWire>(value.clone()).is_ok_and(|wire| wire.0 >= 1) {
                out.push(invalid("expected a TCP port from 1 to 65535"));
            }
        }
        Shape::Credential => {
            if !value
                .as_str()
                .is_some_and(|s| mask_references(s, "reference").1)
            {
                out.push(invalid("credentials must be references"));
            }
        }
        Shape::NatsUrl => {
            if serde_yaml_ng::from_value::<NatsUrlWire>(value.clone())
                .ok()
                .and_then(|wire| super::_nats::nats_loopback_port(&wire.0))
                .is_none()
            {
                out.push(invalid("expected nats://127.0.0.1:<port>"));
            }
        }
        Shape::NatsClusterUrl => {
            if !serde_yaml_ng::from_value::<NatsClusterUrlWire>(value.clone())
                .is_ok_and(|wire| super::_nats::is_nats_address(&wire.0))
            {
                out.push(invalid(super::_nats::NATS_CLUSTER_URL_EXPECTED));
            }
        }
        Shape::SchemaVersion => {
            if !serde_yaml_ng::from_value::<SchemaVersionWire>(value.clone())
                .is_ok_and(|wire| wire.0 >= 1)
            {
                out.push(invalid("expected a positive integer"));
            }
        }
        Shape::Slug | Shape::CompanyName => match value.as_str() {
            Some(s) => {
                if let Err(err) = ProjectSlug::parse(s) {
                    out.push(invalid(&err.to_string()));
                }
            }
            None => out.push(invalid("expected a project slug string")),
        },
        Shape::CompanyDisplayName => {
            match serde_yaml_ng::from_value::<CompanyDisplayNameWire>(value.clone()) {
                Ok(wire) => {
                    if let Err(error) = super::_identity::CompanyName::parse(&wire.0) {
                        out.push(invalid(&error.to_string()));
                    }
                }
                Err(_) => out.push(invalid("expected the company's name as one line of text")),
            }
        }
        Shape::Domain => check_field(Field::Domain, value, path, out),
        Shape::Bool | Shape::CompanyRepository => check_field(Field::Bool, value, path, out),
        Shape::Apps => {
            if let Err(error) = crate::github::inventory(value) {
                out.push(invalid(&error.to_string()));
            }
        }
        Shape::Board => match value {
            Value::Bool(true) => out.push(invalid(
                "name the GitHub project todos are reflected to: `<owner>/<number>` (or `false`)",
            )),
            _ => match serde_yaml_ng::from_value::<BoardWire>(value.clone()) {
                Ok(BoardWire::Disabled(_)) => {}
                Ok(BoardWire::Project(text)) if super::_effective::board_ref(&text).is_some() => {}
                _ => out.push(invalid(
                    "expected `false` or a GitHub project `<owner>/<number>`",
                )),
            },
        },
        Shape::Str | Shape::OwningOrganisation => check_field(Field::Str, value, path, out),
        Shape::OnOff => {
            if serde_yaml_ng::from_value::<OnOff>(value.clone()).is_err() {
                out.push(invalid("expected `on` or `off`"));
            }
        }

        Shape::Identity => match value.as_str() {
            Some(text) if is_identity_template(text) => {}
            Some(_) => out.push(invalid("expected a git author identity `Name <email>`")),
            None => out.push(invalid("expected a string")),
        },
        Shape::Autostart => super::_autostart::check(value, path, out),
        Shape::BranchPrefixes => {
            if !value.is_sequence()
                || !serde_yaml_ng::from_value::<Vec<BranchPrefixWire>>(value.clone())
                    .is_ok_and(|items| items.iter().all(|item| !item.0.trim().is_empty()))
            {
                out.push(invalid("expected a list of nonempty branch prefixes"));
            }
        }
        Shape::StrList | Shape::Profiles => {
            if !value
                .as_sequence()
                .is_some_and(|seq| seq.iter().all(Value::is_string))
            {
                out.push(invalid("expected a list of strings"));
            }
        }
        Shape::ModuleList => match value.as_sequence() {
            Some(seq) => {
                let names: Vec<&str> = Module::ALL.iter().map(|m| m.key()).collect();
                for (i, item) in seq.iter().enumerate() {
                    if item.as_str().and_then(Module::from_key).is_none() {
                        out.push(KeyFinding::new(
                            &join(path, &i.to_string()),
                            FindingKind::InvalidValue,
                            format!("expected one of {}", names.join(", ")),
                        ));
                    }
                }
            }
            None => out.push(invalid("expected a list of modules")),
        },

        Shape::Regenerable => super::_regenerable::check(value, path, out),
        Shape::RetentionWindow => {
            if let Ok(wire) = serde_yaml_ng::from_value::<RetentionWindowWire>(value.clone()) {
                super::_thread_retention::check(&Value::String(wire.0), path, out);
            } else {
                super::_thread_retention::check(value, path, out);
            }
        }
        Shape::SweepCadence => super::_sweep::check(value, path, out),
        Shape::DiskHeadroomFloor => super::_disk_headroom::check(value, path, out),
        Shape::MaxActiveTodos => super::_active_todos::check(value, path, out),
        Shape::Backup => super::_backup::check(value, path, out),
        Shape::Llm => super::_llm::check(value, path, out),
        Shape::Feedback => super::_feedback::check(value, path, out),
        Shape::ReleaseChannel => super::_channel::check(value, path, out),
        Shape::RunnerNotify => super::_notify::check(value, path, out),
        Shape::IngressTunnel => super::_tunnel::check(value, path, out),
        Shape::WatchList => match value.as_sequence() {
            Some(seq) => {
                for (i, item) in seq.iter().enumerate() {
                    let item_path = join(path, &i.to_string());
                    check_record(
                        item,
                        &item_path,
                        &[("remote", Field::Str), ("ref", Field::Str)],
                        &[("purpose", Field::Str)],
                        out,
                    );
                    if let Some(map) = item.as_mapping()
                        && let Some(Value::String(purpose)) = map.get("purpose")
                    {
                        match purpose.as_str() {
                            "upstream" => {}
                            "integration" => {
                                if let Some(Value::String(git_ref)) = map.get("ref") {
                                    let valid = git_ref
                                        .strip_prefix("refs/heads/")
                                        .is_some_and(|branch| !branch.is_empty());
                                    if !valid {
                                        out.push(KeyFinding::new(
                                            &join(&item_path, "ref"),
                                            FindingKind::InvalidValue,
                                            "integration watches require a branch ref under refs/heads/",
                                        ));
                                    }
                                }
                            }
                            _ => out.push(KeyFinding::new(
                                &join(&item_path, "purpose"),
                                FindingKind::InvalidValue,
                                "expected \"upstream\" or \"integration\"",
                            )),
                        }
                    }
                }
            }
            None => out.push(invalid("expected a list of `{remote, ref}`")),
        },
    }
}

fn check_field(field: Field, value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let message = match (field, value) {
        (Field::Str, Value::String(_)) | (Field::Bool, Value::Bool(_)) => None,
        (Field::Str, _) => Some("expected a string".to_owned()),
        (Field::Bool, _) => Some("expected true or false".to_owned()),
        (Field::NonEmptyStr, Value::String(s)) if !s.trim().is_empty() => None,
        (Field::NonEmptyStr, _) => Some("expected a non-empty string".to_owned()),
        (Field::Domain, Value::String(s)) => DomainName::parse(s).err().map(|e| e.to_string()),
        (Field::Domain, _) => Some("expected a domain name string".to_owned()),
    };
    if let Some(message) = message {
        out.push(KeyFinding::new(path, FindingKind::InvalidValue, message));
    }
}

/// A mapping of fields: every required field present, no field outside
/// required and optional, each of its shape.
fn check_record(
    value: &Value,
    path: &str,
    required: &[(&str, Field)],
    optional: &[(&str, Field)],
    out: &mut Vec<KeyFinding>,
) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    for (field, _) in required {
        if !map.contains_key(*field) {
            out.push(KeyFinding::new(
                &join(path, field),
                FindingKind::Missing,
                "missing",
            ));
        }
    }
    for (key, field_value) in map {
        let name = key_text(key);
        let child = join(path, &name);
        let shape = required
            .iter()
            .chain(optional)
            .find(|(n, _)| *n == name)
            .map(|(_, shape)| *shape);
        match shape {
            Some(shape) => check_field(shape, field_value, &child, out),
            None => out.push(KeyFinding::new(
                &child,
                FindingKind::UnknownKey,
                "unknown key",
            )),
        }
    }
}

/// Whether `text` is a git author identity `Name <email>` once its
/// references are expanded. References are judged when read; here each
/// stands for a value that fits, and a value made only of references is
/// accepted.
fn is_identity_template(text: &str) -> bool {
    let (masked, only_references) = mask_references(text, "r@r");
    only_references || is_identity(&masked)
}

fn is_identity(text: &str) -> bool {
    let Some(inner) = text.strip_suffix('>') else {
        return false;
    };
    let Some((name, email)) = inner.split_once(" <") else {
        return false;
    };
    let name_ok = !name.trim().is_empty() && !name.contains(['<', '>']);
    let email_ok = !email.contains(['<', '>']) && !email.contains(char::is_whitespace);
    let at_ok = email
        .split_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty());
    name_ok && email_ok && at_ok
}

/// `doc` without the keys its layer does not permit; unknown keys stay. A
/// mapping emptied by the removal is removed too, and so is a malformed
/// container (anything but a mapping where the schema has one): it is a
/// finding of its own and must not hide the other layer's keys below it.
pub(crate) fn permitted(doc: &Value, layer: LayerKind) -> Value {
    filter_node(&schema(), doc, layer).unwrap_or(Value::Mapping(Mapping::new()))
}

fn filter_node(node: &Node, value: &Value, layer: LayerKind) -> Option<Value> {
    match node {
        Node::Leaf(rule, _) => rule.permits(layer, value).then(|| value.clone()),
        Node::Map { children, open } => {
            let mapping = value.as_mapping()?;
            let mut out = Mapping::new();
            for (key, child) in mapping {
                let schema = key
                    .as_str()
                    .and_then(|name| child_schema(children, open.as_deref(), name));
                let kept = match schema {
                    Some(schema) => filter_node(schema, child, layer),
                    None => Some(child.clone()),
                };
                if let Some(kept) = kept {
                    out.insert(key.clone(), kept);
                }
            }
            (out.is_empty() == mapping.is_empty()).then_some(Value::Mapping(out))
        }
    }
}

/// The values reads answer for unset keys of `layer`'s own keys.
pub(crate) fn defaults(layer: LayerKind) -> Value {
    let mut root = Mapping::new();
    let text = |s: &str| Value::String(s.to_owned());
    match layer {
        LayerKind::Global => {
            insert_at(
                &mut root,
                &["modules", Module::History.key()],
                Value::Bool(true),
            );
            insert_at(&mut root, &["ticks"], text("on"));
            insert_at(
                &mut root,
                &[super::_channel::CHANNEL_KEY],
                text(super::_channel::ReleaseChannel::default().as_str()),
            );
            insert_at(
                &mut root,
                &["github", "api_url"],
                text(DEFAULT_GITHUB_API_URL),
            );
            insert_at(
                &mut root,
                &["runner", "autostart"],
                super::_autostart::default_value(),
            );
            insert_at(
                &mut root,
                &["runner", "purge_finished_after"],
                text(super::_thread_retention::OFF),
            );
            insert_at(
                &mut root,
                &["runner", "sweep"],
                Value::String(super::_sweep::default_sweep_text()),
            );
            insert_at(
                &mut root,
                &["runner", "disk_headroom_floor"],
                Value::Number(super::_disk_headroom::DEFAULT_DISK_HEADROOM_FLOOR_GIB.into()),
            );
            insert_at(
                &mut root,
                &["runner", "max_active_todos"],
                Value::Number(super::_active_todos::DEFAULT_MAX_ACTIVE_TODOS.get().into()),
            );
            insert_at(
                &mut root,
                &["workflow", "irreversible_sign_off"],
                Value::Bool(false),
            );
            insert_at(&mut root, &["installation", "guest"], Value::Bool(false));
            insert_at(&mut root, &["runner", "build_computer"], Value::Bool(false));
        }
        LayerKind::Project => {
            insert_at(
                &mut root,
                &["modules", Module::Todos.key()],
                Value::Bool(true),
            );
            insert_at(&mut root, &["board"], Value::Bool(false));
            insert_at(&mut root, &["workflow", "domain"], text("sdlc"));
            insert_at(
                &mut root,
                &["ci", "dependency_branch_prefixes"],
                Value::Sequence(vec![text(DEFAULT_DEPENDENCY_BRANCH_PREFIX)]),
            );
            insert_at(&mut root, &["review", "automatic"], Value::Bool(false));
            insert_at(&mut root, &["review", "owner_approval"], Value::Bool(false));
            insert_at(
                &mut root,
                &["review", "contributor_intake"],
                Value::Bool(false),
            );
        }
        // A company home's document is read alone, without defaults.
        LayerKind::Company => {}
    }
    Value::Mapping(root)
}

fn insert_at(root: &mut Mapping, path: &[&str], value: Value) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut node = root;
    for key in parents {
        let entry = node
            .entry(Value::String((*key).to_owned()))
            .or_insert_with(|| Value::Mapping(Mapping::new()));
        let Value::Mapping(next) = entry else { return };
        node = next;
    }
    node.insert(Value::String((*last).to_owned()), value);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    fn judged(findings: &[KeyFinding]) -> Vec<(&str, FindingKind)> {
        findings.iter().map(|f| (f.key.as_str(), f.kind)).collect()
    }

    const GLOBAL_ONLY: &str = "agents: {claude: {git_author: 'A <a@x>'}}\n\
        modules: {history: true}\n\
        ticks: 'off'\nrunner: {notify: 'off', runtime: host, autostart: {enabled: true}, purge_finished_after: 90d, sweep: 15m, disk_headroom_floor: 20}\n\
        github: {api_url: 'http://x'}\n";
    const PROJECT_ONLY: &str = "project: demo\n\
        modules: {todos: false}\n\
        requires: [todos]\n\
        board: acme/7\ngithub: {approvers: [me]}\n\
        workflow: {domain: sdlc}\nevents: {watch: [{remote: origin, ref: main}]}\n\
        runner: {autostart: {enabled: true, work: {bug: false}}}\n";
    const BOTH: &str = "schema_version: 19\nblueprint: {engine: graphify}\n";

    #[test]
    fn the_editor_schema_admits_every_project_layer_key_validation_admits() {
        let doc = format!("{BOTH}{PROJECT_ONLY}");
        assert!(check(&yaml(&doc), LayerKind::Project).is_empty());
        let props = editor_schema()["properties"].as_object().unwrap().clone();
        for key in [
            "schema_version",
            "project",
            "modules",
            "requires",
            "board",
            "github",
            "workflow",
            "events",
            "runner",
            "blueprint",
        ] {
            assert!(props.contains_key(key), "missing project key {key}");
        }
    }

    #[test]
    fn the_editor_schema_marks_each_global_only_key_as_validation_does() {
        for line in GLOBAL_ONLY.lines() {
            let doc = format!("{BOTH}{line}\n");
            assert!(!check(&yaml(&doc), LayerKind::Project).is_empty(), "{line}");
        }
        let schema = editor_schema();
        let props = &schema["properties"];
        for global_only in [
            "agents",
            "ticks",
            "channel",
            "backup",
            "llm",
            "feedback",
            "runtimes",
            "nats",
            "ingress",
            "mcp",
            "mcp_clients",
        ] {
            assert!(
                props.get(global_only).is_none(),
                "editor schema must omit global-only key {global_only}"
            );
        }
        assert!(props["modules"]["properties"].get("history").is_none());
        assert!(props["github"]["properties"].get("api_url").is_none());
        for runner_global in [
            "notify",
            "runtime",
            "purge_finished_after",
            "sweep",
            "disk_headroom_floor",
        ] {
            assert!(
                props["runner"]["properties"].get(runner_global).is_none(),
                "editor schema must omit global-only runner.{runner_global}"
            );
        }
    }

    #[test]
    fn the_editor_schema_marks_an_unknown_key_and_a_wrong_shape() {
        for extra in [
            "publishes: [sdlc]\n",
            "board: true\n",
            "approvals: {prd: robot}\n",
        ] {
            let doc = format!("{BOTH}{extra}");
            assert!(
                !check(&yaml(&doc), LayerKind::Project).is_empty(),
                "{extra}"
            );
        }
        let schema = editor_schema();
        assert_eq!(schema["additionalProperties"], false);
        assert!(schema["properties"].get("publishes").is_none());
        assert!(schema["properties"].get("approvals").is_none());
    }

    #[test]
    fn the_global_schema_reads_runtime_actions_as_validation_does() {
        let schema = layer_json_schema(LayerKind::Global);
        let entry = |actions: &str| {
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nruntimes:\n  t3:\n{actions}")
        };
        let every: String = super::super::_runtime::ACTIONS
            .iter()
            .map(|(name, _)| format!("    {name}: Follow the native {name}.\n"))
            .collect();
        for (doc, valid) in [
            (entry(&every), true),
            (entry("    finish_thread: Settle the thread.\n"), true),
            (entry("    finish_thread: '  '\n"), false),
            // The retired action is an unknown key, not an override.
            (
                entry("    retire_thread: Archive the finished thread.\n"),
                false,
            ),
        ] {
            assert_eq!(
                check(&yaml(&doc), LayerKind::Global).is_empty(),
                valid,
                "{doc}"
            );
        }
        let actions = &schema["properties"]["runtimes"]["additionalProperties"];
        assert_eq!(actions["additionalProperties"], false);
        for (name, _) in super::super::_runtime::ACTIONS {
            assert!(actions["properties"].get(name).is_some(), "{name}");
        }
        assert!(actions["properties"].get("retire_thread").is_none());
    }

    #[test]
    fn the_global_schema_reads_blank_runtime_actions_as_validation_does() {
        for (action, valid) in [
            ("\u{85}", false),
            ("\u{FEFF}", true),
            ("", false),
            (" \t\n\r\u{B}\u{C}", false),
            (
                "\u{A0}\u{1680}\u{2000}\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}",
                false,
            ),
            ("settle", true),
            ("\u{85} settle\u{3000}", true),
            ("\u{1F5C4}", true),
        ] {
            let mut doc = yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nruntimes: {{t3: {{}}}}\n"
            ));
            doc["runtimes"]["t3"]
                .as_mapping_mut()
                .unwrap()
                .insert(Value::from("finish_thread"), Value::from(action));
            assert_eq!(
                check(&doc, LayerKind::Global).is_empty(),
                valid,
                "{action:?}"
            );
        }
    }

    fn window_admitted(window: &str) -> bool {
        let doc = format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{purge_finished_after: {window}}}\n"
        );
        check(&yaml(&doc), LayerKind::Global).is_empty()
    }

    #[test]
    fn validation_and_the_global_schema_admit_and_refuse_retention_windows() {
        let schema = layer_json_schema(LayerKind::Global);
        assert_eq!(
            schema["properties"]["runner"]["properties"]["purge_finished_after"]["pattern"],
            super::super::_thread_retention::WINDOW_PATTERN
        );
        for good in ["90d", "14d", "1s", "off"] {
            assert!(window_admitted(good), "{good}");
        }
        for bad in ["99999999w", "0d", "07d", "7", "7y", "d", "true"] {
            assert!(!window_admitted(bad), "{bad}");
        }
    }

    #[test]
    fn the_editor_schema_requires_the_schema_version() {
        assert_eq!(
            editor_schema()["required"],
            serde_json::json!(["schema_version"])
        );
    }

    #[test]
    fn every_key_of_the_layer_table_is_permitted_in_its_layer() {
        assert_eq!(
            check(&yaml(&format!("{BOTH}{GLOBAL_ONLY}")), LayerKind::Global),
            []
        );
        assert_eq!(
            check(&yaml(&format!("{BOTH}{PROJECT_ONLY}")), LayerKind::Project),
            []
        );
    }

    fn members_admitted(members: &str) -> bool {
        let doc = format!("schema_version: 7\ncompany: acme\nmembers: {members}\n");
        check(&yaml(&doc), LayerKind::Company).is_empty()
    }

    #[test]
    fn the_company_schema_validates_member_entries() {
        let members = &layer_json_schema(LayerKind::Company)["properties"]["members"];
        assert_eq!(
            members["propertyNames"]["pattern"],
            "^[a-z0-9][a-z0-9._-]*$"
        );
        assert_eq!(
            members["additionalProperties"]["required"],
            serde_json::json!(["email"])
        );
        assert_eq!(
            members["additionalProperties"]["additionalProperties"],
            false
        );

        let complete = "{alex: {name: Alex Example, email: alex@example.com, \
                        credentials: {erpnext: '${ALEX_ERPNEXT_LOGIN}'}}}";
        assert!(members_admitted(complete));
        for bad in [
            "{Alex: {email: alex@example.com}}",
            "{alex: {name: Alex}}",
            "{alex: {email: alex}}",
            "{alex: {name: ' ', email: alex@example.com}}",
            "{alex: {email: alex@example.com, role: admin}}",
            "{alex: {email: alex@example.com, credentials: {erpnext: hunter2}}}",
        ] {
            assert!(!members_admitted(bad), "{bad}");
        }
    }

    #[test]
    fn a_company_home_holds_only_its_identity_and_sources() {
        use FindingKind::NotPermittedInLayer as N;
        let company = "schema_version: 1\ncompany: acme\n\
            webhooks: {erp: {secret: '${ERP_HOOK}'}}\n";
        assert_eq!(check(&yaml(company), LayerKind::Company), []);
        assert_eq!(permitted(&yaml(company), LayerKind::Company), yaml(company));
        let layered = yaml(&format!("{BOTH}{PROJECT_ONLY}ticks: 'off'\n"));
        let refused = check(&layered, LayerKind::Company);
        assert!(!refused.is_empty());
        assert!(refused.iter().all(|f| f.kind == N), "{refused:?}");
        assert_eq!(
            permitted(&layered, LayerKind::Company),
            yaml(&format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"))
        );
        for layer in [LayerKind::Global, LayerKind::Project] {
            assert_eq!(
                judged(&check(&yaml("schema_version: 1\ncompany: acme\n"), layer)),
                [("company", N)]
            );
        }
        assert_eq!(
            judged(&check(
                &yaml("schema_version: 1\nwebhooks: {}\n"),
                LayerKind::Global
            )),
            [("webhooks", N)]
        );
        // MCP servers are declared machine-wide or in a company home.
        let servers = yaml("schema_version: 1\nmcp: {}\n");
        for layer in [LayerKind::Global, LayerKind::Company] {
            assert_eq!(check(&servers, layer), []);
        }
        assert_eq!(judged(&check(&servers, LayerKind::Project)), [("mcp", N)]);
        let people = yaml("schema_version: 1\nmembers: {}\nconnectors: {}\nprofiles: [a]\n");
        assert_eq!(check(&people, LayerKind::Company), []);
        for layer in [LayerKind::Global, LayerKind::Project] {
            assert_eq!(
                judged(&check(&people, layer)),
                [("members", N), ("connectors", N), ("profiles", N)]
            );
        }
        // A declared connector gives conversations; no layer holds a switch.
        let switch = yaml("schema_version: 1\nmodules: {conversations: true}\n");
        for layer in [LayerKind::Global, LayerKind::Project] {
            assert_eq!(
                judged(&check(&switch, layer)),
                [("modules.conversations", FindingKind::UnknownKey)]
            );
        }
    }

    #[test]
    fn every_global_only_key_is_refused_in_a_project() {
        let findings = check(
            &yaml(&format!("schema_version: 1\n{GLOBAL_ONLY}")),
            LayerKind::Project,
        );
        use FindingKind::NotPermittedInLayer as N;
        assert_eq!(
            judged(&findings),
            [
                ("agents.claude.git_author", N),
                ("modules.history", N),
                ("ticks", N),
                ("runner.notify", N),
                ("runner.runtime", N),
                ("runner.purge_finished_after", N),
                ("runner.sweep", N),
                ("runner.disk_headroom_floor", N),
                ("github.api_url", N),
            ]
        );
    }

    #[test]
    fn an_engine_command_is_global_only_and_a_project_may_name_a_shipped_adapter() {
        let command = yaml("schema_version: 1\nblueprint: {engine: ./map --json}\n");
        assert_eq!(check(&command, LayerKind::Global), []);
        assert_eq!(
            judged(&check(&command, LayerKind::Project)),
            [("blueprint.engine", FindingKind::NotPermittedInLayer)]
        );
        assert_eq!(
            permitted(&command, LayerKind::Project),
            yaml("schema_version: 1\n")
        );
        let shipped = yaml("schema_version: 1\nblueprint: {engine: graphify}\n");
        assert_eq!(check(&shipped, LayerKind::Project), []);
        assert_eq!(permitted(&shipped, LayerKind::Project), shipped);
    }

    #[test]
    fn every_project_only_key_is_refused_in_the_global_layer() {
        let findings = check(
            &yaml(&format!("schema_version: 1\n{PROJECT_ONLY}")),
            LayerKind::Global,
        );
        assert_eq!(findings.len(), 7, "{findings:?}");
        assert!(
            findings
                .iter()
                .all(|f| f.kind == FindingKind::NotPermittedInLayer)
        );
    }

    #[test]
    fn retired_module_switches_and_requires_entries_are_refused() {
        use FindingKind::{InvalidValue as I, UnknownKey as U};
        for layer in [LayerKind::Global, LayerKind::Project] {
            let doc = yaml(&format!(
                "schema_version: {}\nmodules: {{events: true, blueprint: false}}\n",
                layer.current_schema_version()
            ));
            assert_eq!(
                judged(&check(&doc, layer)),
                [("modules.events", U), ("modules.blueprint", U)]
            );
        }
        let requires = yaml(&format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nrequires: [events, blueprint, todos]\n"
        ));
        assert_eq!(
            judged(&check(&requires, LayerKind::Project)),
            [("requires.0", I), ("requires.1", I)]
        );
    }

    #[test]
    fn shapes_unknown_keys_and_a_missing_version_are_findings() {
        let findings = check(
            &yaml(
                "modules: {core: true, history: 'yes'}\nticks: true\nrunner: {autostart: 3}\n\
                 runtimes: [{name: a, session_id_env: A, start: s, send: s, alive: a, bogus: x}]\n\
                 agents: {tier: deep, order: [claude, true, {a: b}]}\nnope: 1\n",
            ),
            LayerKind::Global,
        );
        use FindingKind::{InvalidValue as I, Missing as M, UnknownKey as U};
        assert_eq!(
            judged(&findings),
            [
                ("schema_version", M),
                ("modules.core", U),
                ("modules.history", I),
                ("ticks", I),
                ("runner.autostart", I),
                ("runtimes", I),
                ("agents.tier", I),
                ("agents.order", I),
                ("nope", U),
            ]
        );
        let empty_order = check(
            &yaml("schema_version: 1\nagents: {order: []}\n"),
            LayerKind::Global,
        );
        assert_eq!(judged(&empty_order), [("agents.order", I)]);
    }

    #[test]
    fn actions_is_an_unknown_key_in_validation_and_the_editor_schema() {
        let text = "schema_version: 3\nproject: demo\nactions: {test: make test}\n";
        assert_eq!(
            judged(&check(&yaml(text), LayerKind::Project)),
            [("actions", FindingKind::UnknownKey)]
        );
        assert!(editor_schema()["properties"].get("actions").is_none());
    }

    #[test]
    fn publishes_is_an_unknown_key() {
        let findings = check(
            &yaml("schema_version: 1\npublishes: [{slug: sdlc, trigger: code}]\n"),
            LayerKind::Project,
        );
        assert_eq!(judged(&findings), [("publishes", FindingKind::UnknownKey)]);
    }

    #[test]
    fn a_git_author_is_an_identity_with_references_standing_for_their_values() {
        for good in [
            "Claude <claude@example.test>",
            "${AUTHOR_NAME} <${AUTHOR_EMAIL}>",
            "Claude <{agents.domain}>",
            "{agents.identity}",
        ] {
            assert!(is_identity_template(good), "{good}");
        }
        for bad in [
            "anonymous",
            "<a@b>",
            "Claude <claude>",
            "Claude <@b>",
            "Claude <a b@c>",
            "Claude a@b",
            "{agents.name} anonymous",
        ] {
            assert!(!is_identity_template(bad), "{bad}");
        }
    }

    #[test]
    fn reads_drop_keys_of_the_other_layer_and_malformed_containers() {
        let doc = yaml(
            "schema_version: 1\nproject: demo\nruntimes: [x]\nrunner: text\ngithub: ~\n\
             agents: ~\nmodules: {todos: true}\nunknown: 1\n",
        );
        assert_eq!(
            permitted(&doc, LayerKind::Project),
            yaml("schema_version: 1\nproject: demo\nmodules: {todos: true}\nunknown: 1\n")
        );
        let findings = check(&doc, LayerKind::Project);
        for key in ["runner", "github", "agents"] {
            assert!(
                findings
                    .iter()
                    .any(|f| f.key == key && f.kind == FindingKind::InvalidValue),
                "{key}: {findings:?}"
            );
        }
    }

    #[test]
    fn global_nats_cluster_url_validation_and_json_schema_match() {
        let schema = layer_json_schema(LayerKind::Global);
        let pattern =
            schema["properties"]["nats"]["properties"]["cluster"]["properties"]["url"]["pattern"]
                .as_str()
                .unwrap();
        assert_eq!(pattern, super::super::_nats::NATS_CLUSTER_URL_PATTERN);
        let cases = [
            ("nats://cluster.example.test:4222", true),
            ("tls://nats.example.test:443", true),
            ("nats://127.0.0.1:1", true),
            ("tls://192.0.2.10:65535", true),
            ("tls://[::1]:443", true),
            ("nats://[2001:db8::1]:4222", true),
            ("tls://[::ffff:127.0.0.1]:443", true),
            ("", false),
            ("nats.example.test:443", false),
            ("http://nats.example.test:443", false),
            ("https://nats.example.test:443", false),
            ("ws://nats.example.test:443", false),
            ("wss://nats.example.test:443", false),
            ("nats+tls://nats.example.test:443", false),
            ("TLS://nats.example.test:443", false),
            ("NATS://cluster.example.test:4222", false),
            ("tls://nats.example.test", false),
            ("tls://nats.example.test:0", false),
            ("tls://nats.example.test:65536", false),
            ("tls://nats.example.test:0443", false),
            ("tls://user:pass@nats.example.test:443", false),
            ("nats://@cluster.example.test:4222", false),
            ("tls://nats.example.test:443/", false),
            ("tls://nats.example.test:443/path", false),
            ("tls://nats.example.test:443?k=v", false),
            ("tls://nats.example.test:443#frag", false),
            ("tls://nats example.test:443", false),
            ("tls://nats.example.test:443 ", false),
            ("tls://nats.example.test:443\n", false),
            ("tls://[::1]", false),
            ("tls://::1:443", false),
            ("tls://[]:443", false),
            ("tls://[:::]:443", false),
            ("tls://[not-ipv6]:443", false),
            ("tls://[1:2:3:4:5:6:7:8:9]:443", false),
        ];
        for (url, expected) in cases {
            let mut doc = yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nnats: {{cluster: {{}}}}\n"
            ));
            doc["nats"]["cluster"]
                .as_mapping_mut()
                .unwrap()
                .insert(Value::from("url"), Value::from(url));
            assert_eq!(
                check(&doc, LayerKind::Global).is_empty(),
                expected,
                "check mismatch for {url:?}"
            );
        }
    }

    #[test]
    fn review_owner_approval_is_project_only_boolean_in_validation_and_schema() {
        let project_ok = yaml(&format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nreview:\n  owner_approval: true\n"
        ));
        assert!(check(&project_ok, LayerKind::Project).is_empty());
        assert_eq!(
            editor_schema()["properties"]["review"]["properties"]["owner_approval"]["type"],
            "boolean"
        );

        let project_bad = yaml(&format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nreview:\n  owner_approval: yes\n"
        ));
        assert_eq!(
            judged(&check(&project_bad, LayerKind::Project)),
            vec![("review.owner_approval", FindingKind::InvalidValue)]
        );

        let global_bad = yaml(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nreview:\n  owner_approval: true\n"
        ));
        assert_eq!(
            judged(&check(&global_bad, LayerKind::Global)),
            vec![("review.owner_approval", FindingKind::NotPermittedInLayer)]
        );
        assert!(
            layer_json_schema(LayerKind::Global)["properties"]
                .get("review")
                .is_none()
        );
    }

    #[test]
    fn installation_guest_is_global_only_boolean_default_false() {
        let global_schema = layer_json_schema(LayerKind::Global);
        assert_eq!(
            global_schema["properties"]["installation"]["properties"]["guest"]["default"],
            serde_json::json!(false)
        );
        assert_eq!(
            global_schema["properties"]["installation"]["properties"]["guest"]["type"],
            "boolean"
        );
        assert!(editor_schema()["properties"].get("installation").is_none());
        assert!(
            layer_json_schema(LayerKind::Company)["properties"]
                .get("installation")
                .is_none()
        );
        for value in ["true", "false"] {
            let doc = format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\ninstallation: {{guest: {value}}}\n"
            );
            assert_eq!(check(&yaml(&doc), LayerKind::Global), [], "{value}");
        }
        for invalid in ["'yes'", "1", "[]"] {
            let doc = format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\ninstallation: {{guest: {invalid}}}\n"
            );
            assert_eq!(
                judged(&check(&yaml(&doc), LayerKind::Global)),
                [("installation.guest", FindingKind::InvalidValue)],
                "{invalid}"
            );
        }
        let project_doc = format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ninstallation: {{guest: true}}\n"
        );
        assert_eq!(
            judged(&check(&yaml(&project_doc), LayerKind::Project)),
            [("installation.guest", FindingKind::NotPermittedInLayer)]
        );
        let company_doc = format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\ninstallation: {{guest: true}}\n"
        );
        assert_eq!(
            judged(&check(&yaml(&company_doc), LayerKind::Company)),
            [("installation.guest", FindingKind::NotPermittedInLayer)]
        );
    }

    #[test]
    fn workflow_irreversible_sign_off_is_boolean_in_global_and_project_and_refused_in_company() {
        let global_schema = layer_json_schema(LayerKind::Global);
        assert_eq!(
            global_schema["properties"]["workflow"]["properties"]["irreversible_sign_off"]["default"],
            serde_json::json!(false)
        );
        let project_schema = editor_schema();
        assert_eq!(
            project_schema["properties"]["workflow"]["properties"]["irreversible_sign_off"]["type"],
            "boolean"
        );
        assert!(
            project_schema["properties"]["workflow"]["properties"]["irreversible_sign_off"]
                .get("default")
                .is_none()
        );
        for (layer, version) in [
            (LayerKind::Global, GLOBAL_SCHEMA_VERSION),
            (LayerKind::Project, PROJECT_SCHEMA_VERSION),
        ] {
            for value in ["true", "false"] {
                let doc = format!(
                    "schema_version: {version}\nworkflow: {{irreversible_sign_off: {value}}}\n"
                );
                assert_eq!(check(&yaml(&doc), layer), [], "{layer:?} {value}");
            }
            for invalid in ["'yes'", "1", "[]"] {
                let doc = format!(
                    "schema_version: {version}\nworkflow: {{irreversible_sign_off: {invalid}}}\n"
                );
                assert_eq!(
                    judged(&check(&yaml(&doc), layer)),
                    [("workflow.irreversible_sign_off", FindingKind::InvalidValue)],
                    "{layer:?} {invalid}"
                );
            }
        }
        let company_doc = format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nworkflow: {{irreversible_sign_off: true}}\n"
        );
        assert_eq!(
            judged(&check(&yaml(&company_doc), LayerKind::Company)),
            [(
                "workflow.irreversible_sign_off",
                FindingKind::NotPermittedInLayer
            )]
        );
        assert!(
            layer_json_schema(LayerKind::Company)["properties"]
                .get("workflow")
                .is_none()
        );
    }

    #[test]
    fn runner_notify_validates_variants_and_publishes_union_schema_globally() {
        let global_schema = layer_json_schema(LayerKind::Global);
        let notify_schema = &global_schema["properties"]["runner"]["properties"]["notify"];
        let variants = notify_schema["anyOf"].as_array().unwrap();
        assert_eq!(variants.len(), 3);
        let connector_variant = variants
            .iter()
            .find(|v| v.get("type").and_then(serde_json::Value::as_str) == Some("object"))
            .unwrap();
        assert_eq!(
            connector_variant["required"],
            serde_json::json!(["company", "connector", "target"])
        );
        assert_eq!(connector_variant["additionalProperties"], false);
        assert!(
            editor_schema()["properties"]["runner"]["properties"]
                .get("notify")
                .is_none()
        );

        let connector_doc = format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n"
        );
        assert_eq!(check(&yaml(&connector_doc), LayerKind::Global), []);
        assert_eq!(
            judged(&check(&yaml(&connector_doc), LayerKind::Project)),
            [("runner.notify", FindingKind::NotPermittedInLayer)]
        );
        assert_eq!(
            check(
                &yaml(&format!(
                    "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  notify: notify-send\n"
                )),
                LayerKind::Global
            ),
            []
        );
        for (invalid, expected) in [
            (
                "runner:\n  notify:\n    company: acme\n    connector: slack\n",
                ("runner.notify.target", FindingKind::Missing),
            ),
            (
                "runner:\n  notify: ''\n",
                ("runner.notify", FindingKind::InvalidValue),
            ),
            (
                "runner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n    extra: 1\n",
                ("runner.notify.extra", FindingKind::UnknownKey),
            ),
            (
                "runner:\n  notify: true\n",
                ("runner.notify", FindingKind::InvalidValue),
            ),
        ] {
            let doc = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n{invalid}");
            assert_eq!(judged(&check(&yaml(&doc), LayerKind::Global)), [expected]);
        }
    }

    #[test]
    fn global_json_schema_and_validation_match_llm_screening_and_transcription() {
        let schema = layer_json_schema(LayerKind::Global);
        let llm = &schema["properties"]["llm"]["properties"];
        assert_eq!(llm["screening"]["type"], "array");
        assert_eq!(llm["screening"]["minItems"], 1);
        assert_eq!(llm["screening"]["items"]["additionalProperties"], false);
        assert_eq!(
            llm["screening"]["items"]["required"],
            serde_json::json!(["url", "model"])
        );
        assert_eq!(llm["transcription"]["type"], "object");
        assert_eq!(llm["transcription"]["additionalProperties"], false);

        let valid = format!(
            "\
schema_version: {GLOBAL_SCHEMA_VERSION}
llm:
  screening:
    - url: http://127.0.0.1:11434/v1
      model: local
    - url: https://fallback.example.test/v1
      model: cloud
      api_key: '${{FALLBACK_KEY}}'
      timeout: 30
  transcription:
    url: http://127.0.0.1:8000/v1
    model: whisper-1
    timeout: 90
"
        );
        assert!(check(&yaml(&valid), LayerKind::Global).is_empty());

        for bad in [
            "llm:\n  screening:\n    url: http://127.0.0.1:11434/v1\n    model: local\n",
            "llm:\n  screening: []\n",
            "llm:\n  screening:\n    - url: http://127.0.0.1:11434/v1\n      model: local\n      max_context_tokens: 8192\n",
        ] {
            let doc = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n{bad}");
            assert!(!check(&yaml(&doc), LayerKind::Global).is_empty(), "{bad}");
        }
    }

    #[test]
    fn null_dependency_branch_prefixes_is_refused_in_project_layer() {
        let doc = yaml(&format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nci:\n  dependency_branch_prefixes: null\n"
        ));
        let findings = check(&doc, LayerKind::Project);
        assert_eq!(
            judged(&findings),
            [("ci.dependency_branch_prefixes", FindingKind::InvalidValue)]
        );
        assert_eq!(
            findings[0].message,
            "expected a list of nonempty branch prefixes"
        );
    }

    #[test]
    fn runner_disk_headroom_floor_validates_bounds_and_publishes_global_schema() {
        let valid = format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  disk_headroom_floor: 42\n"
        );
        assert!(check(&yaml(&valid), LayerKind::Global).is_empty());

        let invalid =
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  disk_headroom_floor: 0\n");
        assert_eq!(
            judged(&check(&yaml(&invalid), LayerKind::Global)),
            [("runner.disk_headroom_floor", FindingKind::InvalidValue)]
        );
    }

    #[test]
    fn runner_max_active_todos_admits_only_a_positive_whole_number() {
        let document = |value: &str| {
            yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  max_active_todos: {value}\n"
            ))
        };
        for layer in [LayerKind::Global, LayerKind::Project] {
            assert!(check(&document("4"), layer).is_empty());
            assert_eq!(
                judged(&check(&document("0"), layer)),
                [("runner.max_active_todos", FindingKind::InvalidValue)]
            );
        }
    }

    #[test]
    fn events_watch_validates_purpose_and_integration_branch_refs() {
        let valid = yaml(&format!(
            concat!(
                "schema_version: {v}\n",
                "project: demo\n",
                "events:\n",
                "  watch:\n",
                "    - {{remote: upstream, ref: refs/heads/main}}\n",
                "    - {{remote: upstream, ref: refs/tags/v1, purpose: upstream}}\n",
                "    - {{remote: origin, ref: refs/heads/release/stable, purpose: integration}}\n",
            ),
            v = PROJECT_SCHEMA_VERSION,
        ));
        assert!(check(&valid, LayerKind::Project).is_empty());

        let bad_purpose = yaml(&format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nevents:\n  watch:\n    - {{remote: origin, ref: refs/heads/release/stable, purpose: release}}\n"
        ));
        assert_eq!(
            judged(&check(&bad_purpose, LayerKind::Project)),
            [("events.watch.0.purpose", FindingKind::InvalidValue)]
        );

        let bad_ref = yaml(&format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nevents:\n  watch:\n    - {{remote: origin, ref: refs/tags/v1.0.0, purpose: integration}}\n"
        ));
        assert_eq!(
            judged(&check(&bad_ref, LayerKind::Project)),
            [("events.watch.0.ref", FindingKind::InvalidValue)]
        );
    }
}
