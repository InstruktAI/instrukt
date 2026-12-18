//! Convert the previous overlay against its own defaults. This is the only
//! reader of profile model chains. No project or company file participates.
use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_yaml_ng::Value;

use super::_agents::{
    self, LEGACY_TODO_ORCHESTRATOR_ROLE, ModelEntry, SDLC_COORDINATOR_ROLE, TODO_OWNER_ROLE,
    invalid, resolve_entry,
};
use super::{Agents, ConfigError, Profile};
use crate::ids::ProfileName;

pub(super) const VERSION: u64 = 4;
const LEGACY_COORDINATOR_ROLE: &str = "coordinator";
const BASE: &str = include_str!("shipped/agents-v4.yaml");

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Tier {
    Light,
    Standard,
    Strong,
    Premium,
}

#[derive(Deserialize)]
struct Axes {
    order: Option<Vec<ProfileName>>,
    tier: Option<Tier>,
}

#[derive(Deserialize)]
struct Chains {
    light: Vec<ModelEntry>,
    standard: Vec<ModelEntry>,
    strong: Vec<ModelEntry>,
    premium: Vec<ModelEntry>,
}

impl Chains {
    fn entries(&self, tier: Tier) -> &[ModelEntry] {
        match tier {
            Tier::Light => &self.light,
            Tier::Standard => &self.standard,
            Tier::Strong => &self.strong,
            Tier::Premium => &self.premium,
        }
    }
}

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ConfigError> {
    serde_yaml_ng::from_value(value).map_err(|e| invalid(e.to_string()))
}

fn candidates(
    axes: &Axes,
    default: &Axes,
    profiles: &BTreeMap<ProfileName, Chains>,
) -> Result<Value, ConfigError> {
    let order = axes
        .order
        .as_ref()
        .or(default.order.as_ref())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| invalid("missing or empty profile order"))?;
    let tier = axes
        .tier
        .or(default.tier)
        .ok_or_else(|| invalid("missing default tier"))?;
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for (name, routed) in order
        .iter()
        .map(|n| (n, false))
        .chain(profiles.keys().map(|n| (n, true)))
    {
        if !seen.insert(name) {
            continue;
        }
        let chains = profiles
            .get(name)
            .ok_or_else(|| invalid(format!("unknown profile {name}")))?;
        let mut distinct = BTreeSet::new();
        for entry in chains.entries(tier) {
            if !distinct.insert(serde_json::to_string(entry).map_err(|e| invalid(e.to_string()))?) {
                continue;
            }
            let mut choice = serde_yaml_ng::to_value(entry).map_err(|e| invalid(e.to_string()))?;
            choice["profile"] = name.as_str().into();
            if routed {
                choice["company_only"] = true.into();
            }
            result.push(choice);
        }
    }
    Ok(Value::Sequence(result))
}

pub(super) fn convert(mut file: Value) -> Result<Value, ConfigError> {
    // Only explicit source keys conflict. Overlay can supply the standing
    // role alongside a custom coordinator, and both may need stored choices.
    if let Some(roles) = file.get("roles").and_then(Value::as_mapping) {
        if roles.contains_key(LEGACY_COORDINATOR_ROLE) && roles.contains_key(SDLC_COORDINATOR_ROLE)
        {
            return Err(ConfigError::AgentsRoleConflict {
                retired: LEGACY_COORDINATOR_ROLE,
                current: SDLC_COORDINATOR_ROLE,
            });
        }
        if roles.contains_key(LEGACY_TODO_ORCHESTRATOR_ROLE) && roles.contains_key(TODO_OWNER_ROLE)
        {
            return Err(ConfigError::AgentsRoleConflict {
                retired: LEGACY_TODO_ORCHESTRATOR_ROLE,
                current: TODO_OWNER_ROLE,
            });
        }
    }
    let had_explicit_owner = file
        .get("roles")
        .and_then(Value::as_mapping)
        .is_some_and(|roles| roles.contains_key(TODO_OWNER_ROLE));
    let base: Value = serde_yaml_ng::from_str(BASE).map_err(|e| invalid(e.to_string()))?;
    let merged = _agents::overlay(base.clone(), file.clone(), &["class", "can"]);
    let mut profiles = BTreeMap::new();
    for (key, value) in merged["profiles"]
        .as_mapping()
        .ok_or_else(|| invalid("expected profiles"))?
    {
        let name: ProfileName = parse(key.clone())?;
        let chains: Chains = parse(value.clone())?;
        let mut account = value.clone();
        let fields = account
            .as_mapping_mut()
            .ok_or_else(|| invalid("expected account"))?;
        for field in ["light", "standard", "strong", "premium"] {
            fields.remove(field);
            if let Some(overrides) = file
                .get_mut("profiles")
                .and_then(|p| p.get_mut(key))
                .and_then(Value::as_mapping_mut)
            {
                overrides.remove(field);
            }
        }
        let profile: Profile = parse(account)?;
        for entries in [
            &chains.light,
            &chains.standard,
            &chains.strong,
            &chains.premium,
        ] {
            if entries.is_empty() {
                return Err(invalid(format!("empty model chain for {name}")));
            }
            for entry in entries {
                resolve_entry(&name, &profile, entry)?;
            }
        }
        profiles.insert(name, chains);
    }
    if !merged["default"].is_mapping() {
        return Err(invalid("expected default mapping"));
    }
    let default: Axes = parse(merged["default"].clone())?;
    if merged["default"].get("candidates").is_some() {
        return Err(invalid("unexpected candidates in old default"));
    }
    let choices = candidates(&default, &default, &profiles)?;
    file["default"]["candidates"] = choices;
    for (role, entry) in merged["roles"]
        .as_mapping()
        .ok_or_else(|| invalid("expected roles"))?
    {
        if !entry.is_mapping() {
            return Err(invalid("expected a role mapping"));
        }
        let axes: Axes = parse(entry.clone())?;
        if entry.get("candidates").is_some() {
            return Err(invalid("unexpected candidates in old role"));
        }
        if axes.order.is_some() || axes.tier.is_some() || base["roles"].get(role).is_some() {
            file["roles"][role.clone()]["candidates"] = candidates(&axes, &default, &profiles)?;
        }
    }
    if let Some(roles) = file.get_mut("roles").and_then(Value::as_mapping_mut) {
        for entry in roles.values_mut() {
            remove_axes(entry);
        }
        if had_explicit_owner {
            roles.remove(LEGACY_TODO_ORCHESTRATOR_ROLE);
        } else if let Some(entry) = roles.remove(LEGACY_TODO_ORCHESTRATOR_ROLE) {
            roles.insert(TODO_OWNER_ROLE.into(), entry);
        }
    }
    remove_axes(&mut file["default"]);
    file["schema_version"] = _agents::VERSION.into();
    let overrides = _agents::overrides_only(file)?;
    Agents::parse(&serde_yaml_ng::to_string(&overrides).map_err(|e| invalid(e.to_string()))?)?;
    Ok(overrides)
}

fn remove_axes(entry: &mut Value) {
    if let Some(fields) = entry.as_mapping_mut() {
        fields.remove("order");
        fields.remove("tier");
    }
}
