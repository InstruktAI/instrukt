//! Role-keyed model choices, validated independently of provider model catalogs.
use super::ConfigError;
use crate::{
    home::Home,
    ids::{ProfileName, ProviderInstanceId},
};
use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;
use std::collections::BTreeMap;

pub const SHIPPED_AGENTS: &str = include_str!("shipped/agents.yaml");
pub(super) const VERSION: u64 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSelection {
    pub profile: ProfileName,
    pub kind: HarnessKind,
    pub instance: ProviderInstanceId,
    pub model: String,
    pub effort: Option<Effort>,
    pub options: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HarnessKind {
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "claude")]
    Claude,
    #[serde(rename = "antigravity")]
    Antigravity,
    #[serde(rename = "cursor")]
    Cursor,
    #[serde(rename = "grok")]
    Grok,
    #[serde(rename = "fx")]
    Fx,
    #[serde(rename = "opencode")]
    OpenCode,
    #[serde(rename = "kiro")]
    Kiro,
    #[serde(rename = "pi")]
    Pi,
    #[serde(rename = "muse")]
    Muse,
    #[serde(rename = "acpRegistry")]
    AcpRegistry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleSelection {
    pub candidates: Vec<RoleCandidate>,
    pub class: crate::capabilities::RoleClass,
    pub can: Vec<crate::capabilities::Allowance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_app: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub instance: ProviderInstanceId,
    pub kind: HarnessKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleCandidate {
    pub profile: ProfileName,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub company_only: bool,
    #[serde(flatten)]
    entry: ModelEntry,
}

/// The role the runner gives a conversation session.
pub const COMPANY_AGENT_ROLE: &str = "company-agent";

/// The focused role the runner gives a nightly product feedback curation session.
pub const FEEDBACK_CURATOR_ROLE: &str = "feedback-curator";

/// The role that drives a todo end-to-end as its continuing engineering owner.
pub const TODO_OWNER_ROLE: &str = "todo-owner";

/// The retired unified driver role normalized at the `agents.yaml` ingestion
/// boundary onto [`TODO_OWNER_ROLE`].
pub(super) const LEGACY_TODO_ORCHESTRATOR_ROLE: &str = "todo-orchestrator";

/// Normalizes a retired `roles.todo-orchestrator` override onto `roles.todo-owner`
/// at the `agents.yaml` ingestion boundary; refuses files explicitly naming both.
pub(super) fn canonicalize_retired_driver_role(file: &mut Value) -> Result<(), ConfigError> {
    let Some(roles) = file.get_mut("roles").and_then(Value::as_mapping_mut) else {
        return Ok(());
    };
    if roles.contains_key(LEGACY_TODO_ORCHESTRATOR_ROLE) && roles.contains_key(TODO_OWNER_ROLE) {
        return Err(ConfigError::AgentsRoleConflict {
            retired: LEGACY_TODO_ORCHESTRATOR_ROLE,
            current: TODO_OWNER_ROLE,
        });
    }
    if let Some(entry) = roles.remove(LEGACY_TODO_ORCHESTRATOR_ROLE) {
        roles.insert(TODO_OWNER_ROLE.into(), entry);
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agents {
    pub schema_version: u64,
    pub default: RoleSelection,
    #[serde(default)]
    pub roles: BTreeMap<String, RoleSelection>,
    pub profiles: BTreeMap<ProfileName, Profile>,
    #[serde(default)]
    pub bundles: BTreeMap<String, Vec<crate::capabilities::Grant>>,
}

pub(super) fn invalid(message: impl Into<String>) -> ConfigError {
    ConfigError::InvalidValue {
        key: "agents.yaml".into(),
        message: message.into(),
    }
}

/// The maps the file merges into the shipped defaults key by key.
const KEYED_MAPS: [&str; 3] = ["roles", "profiles", "bundles"];

fn shipped() -> Result<Value, ConfigError> {
    serde_yaml_ng::from_str(SHIPPED_AGENTS).map_err(|e| invalid(e.to_string()))
}

fn without_empty_keyed_maps(file: &mut Value) {
    if let Some(fields) = file.as_mapping_mut() {
        for key in KEYED_MAPS {
            if fields
                .get(key)
                .is_some_and(|map| map.is_null() || map.as_mapping().is_some_and(|m| m.is_empty()))
            {
                fields.remove(key);
            }
        }
    }
}

/// The effective selection document: the shipped defaults with `file` laid
/// over them. Maps merge by key, a field the file sets replaces the shipped
/// one and a field it leaves out is inherited, and any other value (a list
/// included) replaces whole. One of [`KEYED_MAPS`] that the file gives no
/// entries names nothing, so a bare `roles:` keeps every shipped role.
fn effective(mut file: Value) -> Result<Value, ConfigError> {
    canonicalize_retired_driver_role(&mut file)?;
    Ok(overlay(shipped()?, file, &["class", "can", "candidates"]))
}

pub(super) fn overlay(mut merged: Value, mut file: Value, inherit: &[&str]) -> Value {
    without_empty_keyed_maps(&mut file);
    // A role with no shipped entry takes its omitted class and grants from
    // the effective `default`; a shipped role takes them from its own entry
    // through the overlay.
    let unshipped: Vec<Value> = file
        .get("roles")
        .and_then(Value::as_mapping)
        .into_iter()
        .flat_map(|roles| roles.keys())
        .filter(|name| merged["roles"].get(*name).is_none())
        .cloned()
        .collect();
    super::_merge::overlay(&mut merged, &file);
    let default = merged.get("default").cloned().unwrap_or(Value::Null);
    if let Some(roles) = merged.get_mut("roles").and_then(Value::as_mapping_mut) {
        for name in &unshipped {
            if let Some(fields) = roles.get_mut(name).and_then(Value::as_mapping_mut) {
                for &field in inherit {
                    if !fields.contains_key(field)
                        && let Some(inherited) = default.get(field)
                    {
                        fields.insert(field.into(), inherited.clone());
                    }
                }
            }
        }
    }
    merged
}

/// `file` reduced to the entries that differ from the shipped defaults,
/// keeping `schema_version` first: the inverse of [`effective`].
pub(super) fn overrides_only(mut file: Value) -> Result<Value, ConfigError> {
    canonicalize_retired_driver_role(&mut file)?;
    let mut base = shipped()?;
    without_empty_keyed_maps(&mut file);
    let version = file
        .as_mapping_mut()
        .and_then(|fields| fields.remove("schema_version"));
    if let Some(fields) = base.as_mapping_mut() {
        fields.remove("schema_version");
    }
    super::_merge::prune(&mut file, &base);
    if let Value::Mapping(fields) = file {
        let mut ordered = serde_yaml_ng::Mapping::new();
        if let Some(version) = version {
            ordered.insert("schema_version".into(), version);
        }
        for (key, value) in fields {
            ordered.insert(key, value);
        }
        return Ok(Value::Mapping(ordered));
    }
    Ok(file)
}

impl Agents {
    /// The effective selection `text` states: the shipped defaults with the
    /// file's overrides merged over them, validated as one document. The
    /// file's own `schema_version` names the shape of its overrides, so it is
    /// required and never inherited.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        Self::validated(Self::effective_document(text)?)
    }

    /// Parse `text`, check its version and merge over the shipped defaults.
    pub(super) fn effective_document(text: &str) -> Result<Value, ConfigError> {
        let value: Value = serde_yaml_ng::from_str(text).map_err(|e| invalid(e.to_string()))?;
        match value.get("schema_version") {
            None => {
                return Err(ConfigError::UnknownSchema {
                    path: "agents.yaml".into(),
                });
            }
            Some(found) => {
                if let Some(found) = found.as_u64()
                    && found > VERSION
                {
                    return Err(ConfigError::NewerSchema {
                        path: "agents.yaml".into(),
                        found,
                        current: VERSION,
                    });
                }
                if let Some(found) = found.as_u64()
                    && found < VERSION
                {
                    return Err(ConfigError::UnsupportedSchema {
                        path: "agents.yaml".into(),
                        found,
                        baseline: VERSION,
                    });
                }
            }
        }
        effective(value)
    }

    /// Validates an already-merged effective selection `document`.
    pub(super) fn validated(document: Value) -> Result<Self, ConfigError> {
        let result: Self =
            serde_yaml_ng::from_value(document).map_err(|e| invalid(e.to_string()))?;
        if result.schema_version != VERSION {
            return Err(invalid(
                "unsupported agents schema_version; upgrade instrukt",
            ));
        }
        for entry in std::iter::once(&result.default).chain(result.roles.values()) {
            if !entry.candidates.iter().any(|choice| !choice.company_only) {
                return Err(invalid("candidates must include an ordinary choice"));
            }
            for choice in &entry.candidates {
                result.resolve(choice)?;
            }
        }
        result.capabilities("default")?;
        for role in result.roles.keys() {
            result.capabilities(role)?;
        }
        Ok(result)
    }

    pub fn capabilities(
        &self,
        role: &str,
    ) -> Result<crate::capabilities::Capabilities, ConfigError> {
        use crate::capabilities::{Allowance, Capabilities};
        let entry = self.roles.get(role).unwrap_or(&self.default);
        let mut grants = std::collections::BTreeSet::new();
        for allowance in &entry.can {
            match allowance {
                Allowance::Grant(grant) => {
                    grants.insert(*grant);
                }
                Allowance::Bundle(name) => {
                    let bundle = self
                        .bundles
                        .get(name)
                        .ok_or_else(|| invalid(format!("unknown capability bundle `{name}`")))?;
                    grants.extend(bundle);
                }
            }
        }
        // Focused unattended roles never carry an outbound feedback POST grant,
        // even when an overlay inherits `default` or expands the `all` bundle.
        if entry.class == crate::capabilities::RoleClass::Focused {
            grants.retain(|grant| grant.action != crate::capabilities::Action::FeedbackSubmit);
        }
        Ok(Capabilities {
            role: role.into(),
            class: entry.class,
            grants,
        })
    }

    /// The effective selection: the admitted one when served, else the file
    /// merged over the shipped defaults, or the shipped defaults when there
    /// is no file. A home opened for writing first brings the file to its
    /// current state ([`Self::converge_file`]); any other opening writes and
    /// removes nothing.
    pub fn load(home: &Home) -> Result<Self, ConfigError> {
        if let Some(admitted) = super::_admitted::served(home) {
            return Ok(admitted.agents().clone());
        }
        if home.opening() == crate::home::Opening::Write {
            Self::converge_file(home)?;
        }
        Self::read_file(home)
    }

    /// Read `agents.yaml` merged over the shipped defaults without consulting
    /// `instrukt.yaml` (used when an active company session continues under the
    /// runner's admitted generation while `instrukt.yaml` is temporarily broken).
    pub fn load_agents_only(home: &Home) -> Result<Self, ConfigError> {
        Self::read_file(home)
    }

    /// The selection document text from `agents.yaml`'s bytes (`None` when
    /// there is no file), without reading or writing anything: the shipped
    /// defaults when there is no file.
    pub(super) fn selection_text(agents: Option<Vec<u8>>) -> Result<String, ConfigError> {
        match agents {
            Some(bytes) => String::from_utf8(bytes).map_err(|_| invalid("expected UTF-8")),
            None => Ok(SHIPPED_AGENTS.to_owned()),
        }
    }

    /// The effective selection from `agents.yaml`'s bytes (`None` when there
    /// is no file), without reading or writing anything: the file merged over
    /// the shipped defaults, or the shipped defaults alone when there is none.
    pub(crate) fn from_documents(agents: Option<Vec<u8>>) -> Result<Self, ConfigError> {
        match agents {
            None => Self::validated(shipped()?),
            Some(bytes) => Self::parse(&Self::selection_text(Some(bytes))?),
        }
    }

    pub fn undeclared_roles<'a>(&'a self, installed: &[&str]) -> Vec<&'a str> {
        self.roles
            .keys()
            .map(String::as_str)
            // `company-agent` is the role the runner gives conversation
            // sessions, whatever procedure is published for it.
            .filter(|r| {
                !matches!(*r, "default" | "event-handler" | COMPANY_AGENT_ROLE)
                    && !installed.contains(r)
            })
            .collect()
    }

    fn resolve(&self, choice: &RoleCandidate) -> Result<AgentSelection, ConfigError> {
        let profile = self
            .profiles
            .get(&choice.profile)
            .ok_or_else(|| invalid(format!("unknown profile {}", choice.profile)))?;
        resolve_entry(&choice.profile, profile, &choice.entry)
    }

    /// Ordinary selections retain interleaving. An explicit home order is
    /// authoritative even when none of its accounts have choices; for each
    /// explicitly routed profile absent from the role's own list, fall back to
    /// matching entries in `default.candidates`.
    pub fn select(
        &self,
        role: Option<&str>,
        home_order: Option<&[ProfileName]>,
    ) -> Result<Vec<AgentSelection>, ConfigError> {
        let role_choices = role
            .and_then(|r| self.roles.get(r))
            .map(|entry| entry.candidates.as_slice());
        let choices = role_choices.unwrap_or(&self.default.candidates);
        let Some(order) = home_order else {
            return choices
                .iter()
                .filter(|c| !c.company_only)
                .map(|c| self.resolve(c))
                .collect();
        };
        let mut selected = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for name in order.iter().filter(|name| seen.insert(*name)) {
            if !self.profiles.contains_key(name) {
                return Err(invalid(format!("unknown profile {name}")));
            }
            let matched_role: Vec<_> = choices.iter().filter(|c| c.profile == *name).collect();
            let source = if !matched_role.is_empty() || role_choices.is_none() {
                matched_role
            } else {
                self.default
                    .candidates
                    .iter()
                    .filter(|c| c.profile == *name)
                    .collect()
            };
            for choice in source {
                selected.push(self.resolve(choice)?);
            }
        }
        Ok(selected)
    }

    /// Include routed-only models and accounts with no models, so a new
    /// usage snapshot can also clear marks for removed choices.
    pub fn inventory(&self) -> BTreeMap<&ProfileName, std::collections::BTreeSet<&str>> {
        let mut models: BTreeMap<_, std::collections::BTreeSet<_>> = self
            .profiles
            .keys()
            .map(|name| (name, Default::default()))
            .collect();
        for role in std::iter::once(&self.default).chain(self.roles.values()) {
            for c in &role.candidates {
                models
                    .entry(&c.profile)
                    .or_default()
                    .insert(c.entry.model.as_str());
            }
        }
        models
    }
}

/// Runtime-neutral effort vocabulary; harness membership is checked before selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
    Ultrathink,
    Off,
    Auto,
}
impl Effort {
    pub fn allowed_for(self, kind: HarnessKind) -> bool {
        match kind {
            HarnessKind::Claude => matches!(
                self,
                Self::Low | Self::Medium | Self::High | Self::Xhigh | Self::Max | Self::Ultrathink
            ),
            HarnessKind::Antigravity => {
                matches!(self, Self::Low | Self::Medium | Self::High | Self::Xhigh)
            }
            HarnessKind::Kiro | HarnessKind::Grok => matches!(
                self,
                Self::None | Self::Low | Self::Medium | Self::High | Self::Xhigh | Self::Max
            ),
            HarnessKind::Fx => matches!(
                self,
                Self::Auto | Self::Low | Self::Medium | Self::High | Self::Xhigh | Self::Max
            ),
            HarnessKind::Cursor => matches!(
                self,
                Self::None
                    | Self::Minimal
                    | Self::Low
                    | Self::Medium
                    | Self::High
                    | Self::Xhigh
                    | Self::Max
            ),
            HarnessKind::OpenCode => {
                matches!(self, Self::Low | Self::Medium | Self::High | Self::Xhigh)
            }
            HarnessKind::Pi => matches!(
                self,
                Self::Off
                    | Self::Minimal
                    | Self::Low
                    | Self::Medium
                    | Self::High
                    | Self::Xhigh
                    | Self::Max
            ),
            HarnessKind::Codex | HarnessKind::Muse => matches!(
                self,
                Self::None
                    | Self::Minimal
                    | Self::Low
                    | Self::Medium
                    | Self::High
                    | Self::Xhigh
                    | Self::Max
                    | Self::Ultra
            ),
            HarnessKind::AcpRegistry => true,
        }
    }
}
fn present_effort<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Effort>, D::Error> {
    Effort::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ModelEntry {
    model: String,
    #[serde(
        default,
        deserialize_with = "present_effort",
        skip_serializing_if = "Option::is_none"
    )]
    effort: Option<Effort>,
    #[serde(flatten)]
    settings: BTreeMap<String, serde_json::Value>,
}
#[derive(Serialize, Deserialize)]
enum ContextWindow {
    #[serde(rename = "200k")]
    Standard,
    #[serde(rename = "1m")]
    Extended,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ServiceTier {
    Default,
    Priority,
    Flex,
}
// Extra settings remain per-kind records; effort keeps its semantic type.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CodexSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    service_tier: Option<ServiceTier>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ClaudeSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fast_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_window: Option<ContextWindow>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CursorSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fast_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context_window: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenCodeSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoSettings {}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AcpSettings {
    #[serde(default)]
    options: BTreeMap<String, serde_json::Value>,
}
fn settings<T: serde::de::DeserializeOwned + Serialize>(
    settings: &BTreeMap<String, serde_json::Value>,
) -> Result<BTreeMap<String, serde_json::Value>, ConfigError> {
    let parsed: T = serde_json::from_value(serde_json::Value::Object(
        settings.clone().into_iter().collect(),
    ))
    .map_err(|e| invalid(e.to_string()))?;
    let value = serde_json::to_value(parsed).map_err(|e| invalid(e.to_string()))?;
    serde_json::from_value(value).map_err(|e| invalid(e.to_string()))
}
pub(super) fn resolve_entry(
    name: &ProfileName,
    profile: &Profile,
    entry: &ModelEntry,
) -> Result<AgentSelection, ConfigError> {
    if entry.settings.values().any(serde_json::Value::is_null) {
        return Err(invalid("model fields cannot be null"));
    }
    if entry.model.trim().is_empty() {
        return Err(invalid("model name must be nonempty"));
    }
    if entry
        .effort
        .is_some_and(|effort| !effort.allowed_for(profile.kind))
    {
        return Err(invalid("invalid harness effort value"));
    }
    let mut options = entry.settings.clone();
    match profile.kind {
        HarnessKind::Codex => {
            options = settings::<CodexSettings>(&options)?;
        }
        HarnessKind::Claude => {
            options = settings::<ClaudeSettings>(&options)?;
        }
        HarnessKind::Cursor => {
            options = settings::<CursorSettings>(&options)?;
        }
        HarnessKind::OpenCode => {
            options = settings::<OpenCodeSettings>(&options)?;
        }
        HarnessKind::AcpRegistry => {
            let parsed: AcpSettings =
                serde_json::from_value(serde_json::Value::Object(options.into_iter().collect()))
                    .map_err(|e| invalid(e.to_string()))?;
            options = parsed.options;
            if options
                .values()
                .any(|value| !value.is_string() && !value.is_boolean() && !value.is_number())
            {
                return Err(invalid("ACP native options must be scalar values"));
            }
        }
        HarnessKind::Antigravity
        | HarnessKind::Grok
        | HarnessKind::Fx
        | HarnessKind::Kiro
        | HarnessKind::Pi
        | HarnessKind::Muse => {
            options = settings::<NoSettings>(&options)?;
        }
    }
    Ok(AgentSelection {
        profile: name.clone(),
        kind: profile.kind,
        instance: profile.instance.clone(),
        model: entry.model.clone(),
        effort: entry.effort,
        options,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "pure configuration parser setup")]
mod tests {
    use super::{Agents, ConfigError, SHIPPED_AGENTS};
    #[test]
    fn a_newer_schema_is_refused_before_interpreting_its_profile_shape() {
        let newer = format!(
            "schema_version: {}\nprofiles: {{future: {{kind: future-harness}}}}\n",
            super::VERSION + 1
        );
        assert!(matches!(
            Agents::parse(&newer),
            Err(ConfigError::NewerSchema { found, current, .. })
                if found == super::VERSION + 1 && current == super::VERSION
        ));
    }

    #[test]
    fn a_file_below_the_current_version_is_refused_naming_its_version() {
        let below = format!("schema_version: {}\nroles: {{}}\n", super::VERSION - 1);
        assert!(matches!(
            Agents::parse(&below),
            Err(ConfigError::UnsupportedSchema { found, .. }) if found == super::VERSION - 1
        ));
    }

    #[test]
    fn a_file_naming_neither_coordinator_role_resolves_the_shipped_sdlc_coordinator() {
        let shipped = Agents::parse(SHIPPED_AGENTS).unwrap();
        let kept = Agents::parse(
            "schema_version: 5\nroles: {builder: {candidates: [{profile: codex, model: test}]}}\n",
        )
        .unwrap();
        let role = "sdlc-coordinator";
        let (kept_grants, shipped_grants) = (
            kept.capabilities(role).unwrap(),
            shipped.capabilities(role).unwrap(),
        );
        assert_eq!(
            (kept_grants.class, kept_grants.grants),
            (shipped_grants.class, shipped_grants.grants)
        );
        assert_eq!(
            kept.select(Some(role), None).unwrap(),
            shipped.select(Some(role), None).unwrap()
        );
    }

    #[test]
    fn the_conversation_role_is_never_reported_undeclared_while_an_ordinary_role_is() {
        let agents = Agents::parse(SHIPPED_AGENTS).unwrap();
        let installed: Vec<&str> = agents
            .roles
            .keys()
            .map(String::as_str)
            .filter(|role| *role != "builder" && *role != super::COMPANY_AGENT_ROLE)
            .collect();
        assert_eq!(agents.undeclared_roles(&installed), vec!["builder"]);
    }

    #[test]
    fn handler_defaults_and_unknown_roles_preserve_their_recorded_name() {
        let agents = Agents::parse(SHIPPED_AGENTS).unwrap();
        let handler = agents.capabilities("event-handler").unwrap();
        assert_eq!(handler.class, crate::capabilities::RoleClass::Standing);
        let unknown = agents.capabilities("custom-handler").unwrap();
        assert_eq!(unknown.role, "custom-handler");
        assert_eq!(unknown.class, crate::capabilities::RoleClass::Agent);
    }

    #[test]
    fn shipped_technical_coordinator_resolves_standing_configure_grants() {
        let agents = Agents::parse(SHIPPED_AGENTS).unwrap();
        let role = &agents.roles["technical-coordinator"];
        assert_eq!(role.class, crate::capabilities::RoleClass::Standing);
        let caps = agents.capabilities("technical-coordinator").unwrap();
        assert_eq!(caps.class, crate::capabilities::RoleClass::Standing);
        for action in [
            crate::capabilities::Action::ConfigWrite,
            crate::capabilities::Action::SecretsWrite,
            crate::capabilities::Action::InstallationWrite,
            crate::capabilities::Action::AgentsWrite,
        ] {
            assert!(
                caps.grants
                    .iter()
                    .any(|g| { g.action == action && g.scope == crate::capabilities::Scope::Any }),
                "technical-coordinator missing {action:?} at Any"
            );
        }
    }

    #[test]
    fn shipped_installation_inspector_resolves_standing_configure_grants() {
        let agents = Agents::parse(SHIPPED_AGENTS).unwrap();
        let role = &agents.roles["installation-inspector"];
        assert_eq!(role.class, crate::capabilities::RoleClass::Standing);
        assert_eq!(role.github_app.as_deref(), Some("project"));
        let caps = agents.capabilities("installation-inspector").unwrap();
        assert_eq!(caps.class, crate::capabilities::RoleClass::Standing);
        assert!(caps.grants.iter().any(|g| {
            g.action == crate::capabilities::Action::InstallationWrite
                && g.scope == crate::capabilities::Scope::Any
        }));
        assert!(caps.grants.iter().any(|g| {
            g.action == crate::capabilities::Action::ConfigWrite
                && g.scope == crate::capabilities::Scope::Any
        }));
        assert!(caps.grants.iter().any(|g| {
            g.action == crate::capabilities::Action::BugReport
                && g.scope == crate::capabilities::Scope::Any
        }));
    }

    #[test]
    fn an_unknown_role_class_is_rejected() {
        assert!(
            Agents::parse(&SHIPPED_AGENTS.replacen("class: agent", "class: admin", 1)).is_err()
        );
    }

    #[test]
    fn a_missing_capability_bundle_is_rejected() {
        assert!(
            Agents::parse(&SHIPPED_AGENTS.replacen("can: [all]", "can: [missing]", 1)).is_err()
        );
    }

    #[test]
    fn an_unknown_configured_role_inherits_the_effective_default_capabilities() {
        use crate::capabilities::{Action, RoleClass, Scope};
        let mut edited: serde_yaml_ng::Value = serde_yaml_ng::from_str(SHIPPED_AGENTS).unwrap();
        edited["default"]["class"] = "focused".into();
        edited["default"]["can"] =
            serde_yaml_ng::from_str("[{action: docs-read, scope: own}]").unwrap();
        edited["roles"]["custom"] =
            serde_yaml_ng::from_str("{candidates: [{profile: codex, model: test}]}").unwrap();
        let resolved = Agents::parse(&serde_yaml_ng::to_string(&edited).unwrap()).unwrap();
        let role = resolved.capabilities("custom").unwrap();
        assert_eq!(role.class, RoleClass::Focused);
        assert_eq!(role.scope(Action::DocsRead), Some(Scope::Own));
        assert_eq!(role.scope(Action::CodeCommit), None);
    }

    #[test]
    fn an_explicit_role_class_wins_while_its_missing_grants_use_the_shipped_role() {
        use crate::capabilities::{Action, RoleClass, Scope};
        let mut edited: serde_yaml_ng::Value = serde_yaml_ng::from_str(SHIPPED_AGENTS).unwrap();
        edited["roles"]["builder"]["class"] = "agent".into();
        edited["roles"]["builder"]
            .as_mapping_mut()
            .unwrap()
            .remove("can");
        let role = Agents::parse(&serde_yaml_ng::to_string(&edited).unwrap())
            .unwrap()
            .capabilities("builder")
            .unwrap();
        assert_eq!(role.class, RoleClass::Agent);
        assert_eq!(role.scope(Action::DocsWrite), Some(Scope::Own));
    }

    #[test]
    fn an_explicit_empty_grant_list_wins_while_the_missing_class_uses_the_shipped_role() {
        use crate::capabilities::RoleClass;
        let mut edited: serde_yaml_ng::Value = serde_yaml_ng::from_str(SHIPPED_AGENTS).unwrap();
        edited["roles"]["builder"]
            .as_mapping_mut()
            .unwrap()
            .remove("class");
        edited["roles"]["builder"]["can"] = serde_yaml_ng::from_str("[]").unwrap();
        let role = Agents::parse(&serde_yaml_ng::to_string(&edited).unwrap())
            .unwrap()
            .capabilities("builder")
            .unwrap();
        assert_eq!(role.class, RoleClass::Focused);
        assert!(role.grants.is_empty());
    }

    #[test]
    fn explicit_bundle_edits_win_when_a_role_inherits_its_grant_names() {
        use crate::capabilities::Action;
        let mut edited: serde_yaml_ng::Value = serde_yaml_ng::from_str(SHIPPED_AGENTS).unwrap();
        edited["roles"]["builder"]
            .as_mapping_mut()
            .unwrap()
            .remove("can");
        edited["bundles"]["worker"] = serde_yaml_ng::from_str("[]").unwrap();
        let role = Agents::parse(&serde_yaml_ng::to_string(&edited).unwrap())
            .unwrap()
            .capabilities("builder")
            .unwrap();
        assert_eq!(role.scope(Action::DocsWrite), None);
    }

    #[test]
    fn a_file_naming_one_field_of_a_shipped_role_inherits_its_other_fields() {
        let shipped = Agents::parse(SHIPPED_AGENTS).unwrap();
        let edited = Agents::parse(
            "schema_version: 5\nroles: {builder: {candidates: [{profile: codex, model: test}]}}\n",
        )
        .unwrap();
        let (before, after) = (&shipped.roles["builder"], &edited.roles["builder"]);
        assert_ne!(
            edited.select(Some("builder"), None).unwrap(),
            shipped.select(Some("builder"), None).unwrap()
        );
        assert_eq!(after.class, before.class);
        assert_eq!(after.github_app, before.github_app);
        assert_eq!(
            edited.capabilities("builder").unwrap().grants,
            shipped.capabilities("builder").unwrap().grants
        );
    }

    #[test]
    fn a_list_the_file_sets_replaces_the_shipped_list_whole() {
        let edited = Agents::parse("schema_version: 5\nroles: {builder: {candidates: [{profile: antigravity, model: other}]}}\n").unwrap();
        assert_eq!(edited.select(Some("builder"), None).unwrap().len(), 1);
    }

    #[test]
    fn a_roles_key_with_no_entries_keeps_every_shipped_role() {
        let shipped = Agents::parse(SHIPPED_AGENTS).unwrap();
        let bare = Agents::parse("schema_version: 5\nroles:\n").unwrap();
        assert_eq!(
            bare.roles.keys().collect::<Vec<_>>(),
            shipped.roles.keys().collect::<Vec<_>>()
        );
        assert_eq!(
            bare.capabilities("technical-coordinator").unwrap().grants,
            shipped
                .capabilities("technical-coordinator")
                .unwrap()
                .grants
        );
    }

    #[test]
    fn a_file_stating_no_schema_version_is_refused() {
        assert!(matches!(
            Agents::parse("roles: {builder: {candidates: [{profile: codex, model: test}]}}\n"),
            Err(ConfigError::UnknownSchema { .. })
        ));
    }

    #[test]
    fn an_antigravity_effort_outside_its_vocabulary_is_refused() {
        let edited = "schema_version: 5\ndefault: {candidates: [{profile: antigravity, model: custom, effort: max}]}";
        assert!(matches!(
            Agents::parse(edited),
            Err(ConfigError::InvalidValue { .. })
        ));
    }

    #[test]
    fn a_full_copy_of_the_shipped_defaults_with_one_change_reduces_to_that_change() {
        let mut copy: serde_yaml_ng::Value = serde_yaml_ng::from_str(SHIPPED_AGENTS).unwrap();
        let mut reversed = copy["roles"]["builder"]["candidates"]
            .as_sequence()
            .unwrap()
            .clone();
        reversed.reverse();
        copy["roles"]["builder"]["candidates"] = serde_yaml_ng::Value::Sequence(reversed.clone());

        let reduced = super::overrides_only(copy).unwrap();
        let mut expected: serde_yaml_ng::Value = serde_yaml_ng::from_str(&format!(
            "schema_version: {}\nroles: {{builder: {{}}}}\n",
            super::VERSION
        ))
        .unwrap();
        expected["roles"]["builder"]["candidates"] = serde_yaml_ng::Value::Sequence(reversed);
        assert_eq!(reduced, expected);
    }

    #[test]
    fn reducing_a_file_to_its_overrides_leaves_its_effective_selection_unchanged() {
        let mut edited: serde_yaml_ng::Value = serde_yaml_ng::from_str(SHIPPED_AGENTS).unwrap();
        let mut reversed = edited["roles"]["builder"]["candidates"]
            .as_sequence()
            .unwrap()
            .clone();
        reversed.reverse();
        edited["roles"]["builder"]["candidates"] = serde_yaml_ng::Value::Sequence(reversed);
        edited["roles"]["custom-role"] =
            serde_yaml_ng::from_str("{candidates: [{profile: codex, model: test}]}").unwrap();
        edited["bundles"]["extra"] =
            serde_yaml_ng::from_str("[{action: docs-read, scope: any}]").unwrap();

        let before = super::effective(edited.clone()).unwrap();
        let reduced = super::overrides_only(edited).unwrap();
        let after = super::effective(reduced).unwrap();
        assert_eq!(after, before);
    }

    #[test]
    fn custom_focused_role_cannot_submit() {
        use crate::capabilities::{Action, RoleClass};
        let edited = Agents::parse(
            "schema_version: 5\nroles:\n  custom-focused:\n    class: focused\n    candidates: [{profile: codex, model: test}]\n",
        )
        .unwrap();
        let caps = edited.capabilities("custom-focused").unwrap();
        assert_eq!(caps.class, RoleClass::Focused);
        assert!(!caps.visible(Action::FeedbackSubmit));
        assert!(!caps.admits(Action::FeedbackSubmit, true));
        assert_eq!(caps.scope(Action::FeedbackSubmit), None);
    }

    #[test]
    fn direct_grant_focused_role_cannot_submit() {
        use crate::capabilities::{Action, RoleClass};
        let edited = Agents::parse(
            "schema_version: 5\nroles:\n  direct-focused:\n    class: focused\n    can:\n      - all\n      - {action: feedback-submit, scope: any}\n    candidates: [{profile: codex, model: test}]\n",
        )
        .unwrap();
        let caps = edited.capabilities("direct-focused").unwrap();
        assert_eq!(caps.class, RoleClass::Focused);
        assert!(!caps.visible(Action::FeedbackSubmit));
        assert!(!caps.admits(Action::FeedbackSubmit, true));
        assert_eq!(caps.scope(Action::FeedbackSubmit), None);
    }

    #[test]
    fn builder_role_cannot_submit() {
        use crate::capabilities::{Action, RoleClass};
        let edited = Agents::parse("schema_version: 5\n").unwrap();
        let caps = edited.capabilities("builder").unwrap();
        assert_eq!(caps.class, RoleClass::Focused);
        assert!(!caps.admits(Action::FeedbackSubmit, true));
    }

    #[test]
    fn feedback_curator_role_cannot_submit() {
        use crate::capabilities::{Action, RoleClass};
        let edited = Agents::parse("schema_version: 5\n").unwrap();
        let caps = edited.capabilities(super::FEEDBACK_CURATOR_ROLE).unwrap();
        assert_eq!(caps.class, RoleClass::Focused);
        assert!(!caps.admits(Action::FeedbackSubmit, true));
    }

    #[test]
    fn standing_and_orchestrator_roles_can_submit() {
        use crate::capabilities::Action;
        let edited = Agents::parse("schema_version: 5\n").unwrap();

        let default_role = edited.capabilities("default").unwrap();
        assert!(default_role.visible(Action::FeedbackSubmit));
        assert!(default_role.admits(Action::FeedbackSubmit, false));

        let company = edited.capabilities("company-agent").unwrap();
        assert!(company.admits(Action::FeedbackSubmit, false));

        let orchestrator = edited.capabilities("todo-owner").unwrap();
        assert!(orchestrator.admits(Action::FeedbackSubmit, false));

        let integrator = edited.capabilities("integrator").unwrap();
        assert!(integrator.admits(Action::FeedbackSubmit, false));
    }

    #[test]
    fn role_overlay_preserves_other_grants() {
        use crate::capabilities::{Action, RoleClass, Scope};
        let edited = Agents::parse(
            "schema_version: 5\nroles:\n  custom-focused:\n    class: focused\n    candidates: [{profile: codex, model: test}]\n",
        )
        .unwrap();
        let caps = edited.capabilities("custom-focused").unwrap();
        assert_eq!(caps.class, RoleClass::Focused);
        assert_eq!(caps.scope(Action::FeedbackSubmit), None);
        assert_eq!(caps.scope(Action::DocsRead), Some(Scope::Any));
        assert_eq!(caps.scope(Action::SafetyCheck), Some(Scope::Any));
        assert!(caps.admits(Action::DocsRead, false));
        assert!(caps.visible(Action::DocsRead));

        let curator = edited.capabilities(super::FEEDBACK_CURATOR_ROLE).unwrap();
        assert_eq!(curator.class, RoleClass::Focused);
        assert_eq!(curator.scope(Action::DocsRead), Some(Scope::Any));
        assert_eq!(curator.scope(Action::OperatorAlert), Some(Scope::Own));
        assert!(!curator.admits(Action::WorkspaceWrite, true));
        assert!(!curator.admits(Action::DocsWrite, true));
    }

    #[test]
    fn the_shipped_builder_may_not_alert_the_operator() {
        let shipped = Agents::parse("schema_version: 5\n").unwrap();
        let builder = shipped.capabilities("builder").unwrap();
        assert!(!builder.admits(crate::capabilities::Action::OperatorAlert, true));
    }

    #[test]
    fn shipped_todo_owner_uses_high_effort_and_prunes_retired_conveyor_roles() {
        let shipped = Agents::parse("schema_version: 5\n").unwrap();
        for retired in [
            "todo-orchestrator",
            "diagnoser",
            "diagnosis-driver",
            "drift-analyzer",
            "deferrer",
            "finalizer",
        ] {
            assert!(
                !shipped.roles.contains_key(retired),
                "shipped roles must omit retired `{retired}`"
            );
        }
        let owner = shipped.select(Some(super::TODO_OWNER_ROLE), None).unwrap();
        assert_eq!(owner.len(), 3);
        assert!(owner.iter().all(|c| c.effort == Some(super::Effort::High)));
        let architect = shipped.select(Some("architect"), None).unwrap();
        assert!(architect.iter().all(|c| c.model != "claude-fable-5-2"));
        assert!(architect.iter().any(|c| c.model == "claude-opus-5-6"));
    }

    #[test]
    fn retired_todo_orchestrator_override_normalizes_onto_todo_owner() {
        let yaml = "schema_version: 5\nroles:\n  todo-orchestrator:\n    candidates:\n      - {profile: claude, model: claude-custom, effort: high}\n";
        let loaded = Agents::parse(yaml).unwrap();
        assert!(!loaded.roles.contains_key("todo-orchestrator"));
        let owner = loaded.select(Some("todo-owner"), None).unwrap();
        assert_eq!(owner.len(), 1);
        assert_eq!(owner[0].model, "claude-custom");
        assert_eq!(
            loaded.roles["todo-owner"].github_app.as_deref(),
            Some("author")
        );
        let reduced = super::overrides_only(serde_yaml_ng::from_str(yaml).unwrap()).unwrap();
        assert!(reduced["roles"].get("todo-orchestrator").is_none());
        assert_eq!(
            reduced["roles"]["todo-owner"]["candidates"][0]["model"].as_str(),
            Some("claude-custom")
        );
    }

    #[test]
    fn explicit_todo_orchestrator_and_todo_owner_override_conflicts() {
        let yaml = "schema_version: 5\nroles:\n  todo-orchestrator: {}\n  todo-owner: {}\n";
        let err = Agents::parse(yaml).unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::AgentsRoleConflict {
                    retired: "todo-orchestrator",
                    current: "todo-owner",
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn company_routed_profile_falls_back_to_default_without_mixing_explicit_role_choices() {
        let shipped = Agents::parse(super::SHIPPED_AGENTS).unwrap();
        let cursor = crate::ids::ProfileName::parse("cursor").unwrap();
        let claude = crate::ids::ProfileName::parse("claude").unwrap();

        // Shipped roles omit the 8 company_only profiles; explicit routing falls back to `default`.
        for role in shipped.roles.keys() {
            let picks = shipped
                .select(Some(role), Some(std::slice::from_ref(&cursor)))
                .unwrap();
            assert_eq!(
                picks.len(),
                1,
                "role {role} should fall back to default for cursor"
            );
            assert_eq!(picks[0].profile, cursor);
            assert_eq!(picks[0].model, "auto");
        }

        // When the role already lists a profile, `default` entries for that profile are NOT mixed in.
        let builder_claude = shipped
            .select(Some("builder"), Some(std::slice::from_ref(&claude)))
            .unwrap();
        assert_eq!(builder_claude.len(), 1);
        assert_eq!(builder_claude[0].model, "claude-opus-5-6");

        // When neither the role nor `default` lists the routed profile, selection is empty.
        let narrowed = Agents::parse(
            "schema_version: 5\ndefault: {candidates: [{profile: codex, model: gpt-6.1-sol}]}\nroles: {builder: {candidates: [{profile: codex, model: gpt-6.1-sol}]}}\n",
        )
        .unwrap();
        assert!(
            narrowed
                .select(Some("builder"), Some(std::slice::from_ref(&claude)))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn existing_agents_config_naming_retired_diagnoser_still_loads() {
        let partial = "schema_version: 5\nroles:\n  diagnoser:\n    candidates:\n      - {profile: codex, model: gpt-6.3-astra, effort: high}\n";
        let loaded = Agents::parse(partial).unwrap();
        let entry = loaded.roles.get("diagnoser").unwrap();
        assert_eq!(entry.class, loaded.default.class);
        assert_eq!(entry.candidates.len(), 1);
        assert_eq!(
            loaded.select(Some("diagnoser"), None).unwrap()[0].model,
            "gpt-6.3-astra"
        );

        let with_app = "schema_version: 5\nroles:\n  diagnoser:\n    github_app: author\n";
        let loaded_app = Agents::parse(with_app).unwrap();
        assert_eq!(
            loaded_app.roles["diagnoser"].github_app.as_deref(),
            Some("author")
        );
        assert!(
            !loaded_app
                .select(Some("diagnoser"), None)
                .unwrap()
                .is_empty()
        );
    }
}
