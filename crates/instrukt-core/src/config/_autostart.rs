//! `runner.autostart` configuration: explicit master kill-switch and separate
//! `prep` / `work` phase toggles with boolean kind leaves
//! (`project/instrukt/spec/feature/configuration/layered-configuration`,
//! `project/instrukt/spec/feature/runner/work-dispatch`).

use serde_yaml_ng::{Mapping, Value};

use super::_error::{ConfigError, FindingKind};
use super::_interpolate::{join, key_text};
use super::_schema::KeyFinding;

const PHASE_KEYS: [&str; 5] = ["enabled", "feature", "change", "bug", "task"];
const KIND_KEYS: [&str; 4] = ["feature", "change", "bug", "task"];

fn default_true() -> bool {
    true
}

/// The lifecycle phase gated by `runner.autostart`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AutostartPhase {
    /// Automatic pickup into preparation.
    Prep,
    /// Entry into build/implementation and approved task execution.
    Work,
}

impl AutostartPhase {
    /// The canonical phase name (`prep` or `work`).
    pub fn as_str(self) -> &'static str {
        match self {
            AutostartPhase::Prep => "prep",
            AutostartPhase::Work => "work",
        }
    }
}

/// Per-phase autostart controls (`runner.autostart.prep` or `runner.autostart.work`).
///
/// `enabled` hard-gates the phase; omitted kind booleans default to `true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutostartPhaseConfig {
    /// Hard gate for this phase; false disables all kinds in this phase.
    #[serde(default = "default_true")]
    #[schemars(extend("default" = true))]
    pub enabled: bool,
    /// Whether `feature` todos are permitted in this phase.
    #[serde(default = "default_true")]
    #[schemars(extend("default" = true))]
    pub feature: bool,
    /// Whether `change` todos are permitted in this phase.
    #[serde(default = "default_true")]
    #[schemars(extend("default" = true))]
    pub change: bool,
    /// Whether `bug` todos are permitted in this phase.
    #[serde(default = "default_true")]
    #[schemars(extend("default" = true))]
    pub bug: bool,
    /// Whether `task` todos are permitted in this phase.
    #[serde(default = "default_true")]
    #[schemars(extend("default" = true))]
    pub task: bool,
}

impl Default for AutostartPhaseConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            feature: true,
            change: true,
            bug: true,
            task: true,
        }
    }
}

impl AutostartPhaseConfig {
    /// Whether `kind` is enabled within this phase (ignoring the phase `enabled` gate).
    pub fn allows_kind(&self, kind: &str) -> bool {
        match kind {
            "feature" => self.feature,
            "change" => self.change,
            "bug" => self.bug,
            "task" => self.task,
            _ => false,
        }
    }

    /// Whether this phase permits automatic progression for `kind`:
    /// requires both `self.enabled` and the kind's toggle.
    pub fn allows(&self, kind: &str) -> bool {
        self.enabled && self.allows_kind(kind)
    }
}

/// Automatic todo pickup controls with a master kill-switch and separate preparation (`prep`) and build/work (`work`) phase gates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutostartConfig {
    /// Master kill-switch for automatic todo pickup; false stops all automatic pickup across both prep and work.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    pub enabled: bool,
    /// Automatic pickup controls for entering preparation; omitted kind booleans default to true under this phase gate.
    #[serde(default)]
    pub prep: AutostartPhaseConfig,
    /// Automatic pickup and continuing-orchestrator entry controls for build/implementation and approved task execution; omitted kind booleans default to true under this phase gate.
    #[serde(default)]
    pub work: AutostartPhaseConfig,
}

impl AutostartConfig {
    /// Whether automatic pickup/progression is permitted for `phase` and `kind`:
    /// requires the master kill-switch `enabled` and the phase gate for `kind`.
    pub fn allows(&self, phase: AutostartPhase, kind: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let phase_cfg = match phase {
            AutostartPhase::Prep => &self.prep,
            AutostartPhase::Work => &self.work,
        };
        phase_cfg.allows(kind)
    }
}

/// Global-layer defaults for `runner.autostart`: master `enabled: false`,
/// both phases and all four kinds `true`.
pub(super) fn default_value() -> Value {
    let phase = || phase_mapping(true, true, true, true, true);
    let mut root = Mapping::new();
    root.insert(Value::String("enabled".to_owned()), Value::Bool(false));
    root.insert(Value::String("prep".to_owned()), Value::Mapping(phase()));
    root.insert(Value::String("work".to_owned()), Value::Mapping(phase()));
    Value::Mapping(root)
}

fn phase_mapping(enabled: bool, feature: bool, change: bool, bug: bool, task: bool) -> Mapping {
    let mut map = Mapping::new();
    map.insert(Value::String("enabled".to_owned()), Value::Bool(enabled));
    map.insert(Value::String("feature".to_owned()), Value::Bool(feature));
    map.insert(Value::String("change".to_owned()), Value::Bool(change));
    map.insert(Value::String("bug".to_owned()), Value::Bool(bug));
    map.insert(Value::String("task".to_owned()), Value::Bool(task));
    map
}

/// Validates a current-schema `runner.autostart` value against the strict
/// `{enabled, prep, work}` mapping shape (no retired boolean form or extra keys).
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        let message = if value.is_bool() {
            "retired boolean form; expected a mapping with optional keys `enabled`, `prep`, and `work`"
        } else {
            "expected a mapping with optional keys `enabled`, `prep`, and `work`"
        };
        out.push(KeyFinding::new(path, FindingKind::InvalidValue, message));
        return;
    };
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
            "enabled" => {
                if !child.is_bool() {
                    out.push(KeyFinding::new(
                        &child_path,
                        FindingKind::InvalidValue,
                        "expected true or false",
                    ));
                }
            }
            "prep" | "work" => check_phase(child, &child_path, out),
            _ => out.push(KeyFinding::new(
                &child_path,
                FindingKind::UnknownKey,
                "unknown key",
            )),
        }
    }
}

fn check_phase(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping with optional boolean keys `enabled`, `feature`, `change`, `bug`, and `task`",
        ));
        return;
    };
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
        if PHASE_KEYS.contains(&name) {
            if !child.is_bool() {
                out.push(KeyFinding::new(
                    &child_path,
                    FindingKind::InvalidValue,
                    "expected true or false",
                ));
            }
        } else {
            out.push(KeyFinding::new(
                &child_path,
                FindingKind::UnknownKey,
                "unknown key",
            ));
        }
    }
}

/// Parses the effective (defaults + global + project) `runner.autostart` value
/// with zero legacy dual-shape branching.
pub(super) fn from_effective(value: Option<&Value>) -> Result<AutostartConfig, ConfigError> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(AutostartConfig::default());
    };
    serde_yaml_ng::from_value(value.clone()).map_err(|_| {
        invalid(
            "runner.autostart",
            "expected a mapping with optional keys `enabled`, `prep`, and `work`",
        )
    })
}

fn invalid(key: &str, message: &str) -> ConfigError {
    ConfigError::InvalidValue {
        key: key.to_owned(),
        message: message.to_owned(),
    }
}

/// Forward-migrates a legacy `runner.autostart` value (`bool` or `{<kind>: bool}`)
/// to the explicit `{enabled, prep, work}` mapping. When migrating a legacy
/// project kind map overlaid on `global`, kinds explicitly defined in `global`
/// are omitted from the project phase maps so `overlay` preserves live
/// inheritance instead of materializing `false` or copying machine-local state.
/// Values that are neither a boolean nor a mapping of known legacy work kinds
/// (`feature`, `change`, `bug`, `task`) to booleans are left untouched so
/// validation reports unknown keys and invalid values.
pub(super) fn migrate_legacy_for(
    value: Value,
    kind: super::_schema::LayerKind,
    global: Option<&Value>,
) -> Value {
    match value {
        Value::Bool(false) => {
            let mut root = Mapping::new();
            root.insert(Value::String("enabled".to_owned()), Value::Bool(false));
            Value::Mapping(root)
        }
        Value::Bool(true) => {
            let mut root = Mapping::new();
            root.insert(Value::String("enabled".to_owned()), Value::Bool(true));
            let phase = match kind {
                super::_schema::LayerKind::Global => {
                    let mut p = Mapping::new();
                    p.insert(Value::String("enabled".to_owned()), Value::Bool(true));
                    p
                }
                super::_schema::LayerKind::Project | super::_schema::LayerKind::Company => {
                    phase_mapping(true, true, true, true, true)
                }
            };
            root.insert(
                Value::String("prep".to_owned()),
                Value::Mapping(phase.clone()),
            );
            root.insert(Value::String("work".to_owned()), Value::Mapping(phase));
            Value::Mapping(root)
        }
        Value::Mapping(map)
            if map.iter().all(|(k, v)| {
                k.as_str().is_some_and(|name| KIND_KEYS.contains(&name)) && v.is_bool()
            }) =>
        {
            let inherit_global = kind == super::_schema::LayerKind::Project;
            let p_has_true = KIND_KEYS
                .iter()
                .any(|work_kind| map.get(*work_kind).and_then(Value::as_bool) == Some(true));
            let build_phase = |phase: &str| {
                let mut phase_map = Mapping::new();
                let global_pins_any_kind = inherit_global
                    && global.is_some_and(|g| global_has_explicit_phase_kind(g, phase));
                if p_has_true {
                    phase_map.insert(Value::String("enabled".to_owned()), Value::Bool(true));
                } else if !global_pins_any_kind {
                    phase_map.insert(Value::String("enabled".to_owned()), Value::Bool(false));
                }
                for work_kind in KIND_KEYS {
                    match map.get(work_kind).and_then(Value::as_bool) {
                        Some(explicit) => {
                            phase_map
                                .insert(Value::String(work_kind.to_owned()), Value::Bool(explicit));
                        }
                        None if inherit_global
                            && global.is_some_and(|g| {
                                global_defines_phase_kind(g, phase, work_kind)
                            }) =>
                        {
                            // Omit so overlay preserves live inheritance from global.
                        }
                        None => {
                            phase_map
                                .insert(Value::String(work_kind.to_owned()), Value::Bool(false));
                        }
                    }
                }
                phase_map
            };
            let global_pins_any = inherit_global
                && global.is_some_and(|g| {
                    global_has_explicit_phase_kind(g, "prep")
                        || global_has_explicit_phase_kind(g, "work")
                });
            let mut root = Mapping::new();
            if p_has_true {
                root.insert(Value::String("enabled".to_owned()), Value::Bool(true));
            } else if !global_pins_any {
                root.insert(Value::String("enabled".to_owned()), Value::Bool(false));
            }
            root.insert(
                Value::String("prep".to_owned()),
                Value::Mapping(build_phase("prep")),
            );
            root.insert(
                Value::String("work".to_owned()),
                Value::Mapping(build_phase("work")),
            );
            Value::Mapping(root)
        }
        other => other,
    }
}

/// Whether `global` explicitly defines `runner.autostart.<phase>.<work_kind>`
/// (as opposed to leaving kinds to default under a phase gate).
fn global_defines_phase_kind(global: &Value, phase: &str, work_kind: &str) -> bool {
    global
        .get("runner")
        .and_then(|runner| runner.get("autostart"))
        .and_then(|autostart| autostart.get(phase))
        .and_then(Value::as_mapping)
        .and_then(|phase_map| phase_map.get(work_kind))
        .is_some_and(Value::is_bool)
}

/// Whether `global` explicitly defines any kind boolean under
/// `runner.autostart.<phase>`.
fn global_has_explicit_phase_kind(global: &Value, phase: &str) -> bool {
    KIND_KEYS
        .iter()
        .any(|work_kind| global_defines_phase_kind(global, phase, work_kind))
}

/// Strict JSON Schema for `runner.autostart`: derived from [`AutostartConfig`].
pub(super) fn json_schema() -> serde_json::Value {
    super::_schema::schema_for::<AutostartConfig>()
}

#[cfg(test)]
mod tests {
    use super::{AutostartConfig, AutostartPhase, AutostartPhaseConfig, check, from_effective};
    use crate::config::_effective::effective_value;
    use crate::config::{FindingKind, GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
    use serde_yaml_ng::Value;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn defaults_disable_master_and_enable_all_phases_and_kinds() {
        let eff = effective_value(None, None).unwrap();
        let cfg = from_effective(eff.get("runner").and_then(|r| r.get("autostart"))).unwrap();
        assert!(!cfg.enabled);
        assert!(cfg.prep.enabled);
        assert!(cfg.work.enabled);
        for kind in ["feature", "change", "bug", "task"] {
            assert!(cfg.prep.allows(kind), "prep.{kind}");
            assert!(cfg.work.allows(kind), "work.{kind}");
            assert!(!cfg.allows(AutostartPhase::Prep, kind));
            assert!(!cfg.allows(AutostartPhase::Work, kind));
        }
    }

    #[test]
    fn phase_config_allows_requires_phase_enabled_and_known_kind() {
        let phase = AutostartPhaseConfig {
            enabled: false,
            feature: true,
            change: true,
            bug: true,
            task: true,
        };
        assert!(!phase.allows("change"));
        assert!(!AutostartPhaseConfig::default().allows("unknown"));
    }

    #[test]
    fn project_partial_override_preserves_global_fields_and_defaults_omitted_kinds_true() {
        let global = yaml(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  autostart:\n    enabled: true\n    work:\n      feature: false\n"
        ));
        let project = yaml(&format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nrunner:\n  autostart:\n    work:\n      feature: true\n      bug: false\n"
        ));
        let eff = effective_value(Some(&global), Some(&project)).unwrap();
        let cfg = from_effective(eff.get("runner").and_then(|r| r.get("autostart"))).unwrap();
        assert!(cfg.allows(AutostartPhase::Prep, "bug"));
        assert!(cfg.allows(AutostartPhase::Work, "feature"));
        assert!(cfg.allows(AutostartPhase::Work, "change"));
        assert!(!cfg.allows(AutostartPhase::Work, "bug"));
        assert!(cfg.allows(AutostartPhase::Work, "task"));
    }

    #[test]
    fn master_enabled_false_overrides_enabled_phases_and_kinds() {
        let cfg = AutostartConfig {
            enabled: false,
            prep: AutostartPhaseConfig::default(),
            work: AutostartPhaseConfig::default(),
        };
        assert!(!cfg.allows(AutostartPhase::Prep, "change"));
        assert!(!cfg.allows(AutostartPhase::Work, "change"));
    }

    #[test]
    fn prep_enabled_false_blocks_prep_while_work_remains_open() {
        let cfg = AutostartConfig {
            enabled: true,
            prep: AutostartPhaseConfig {
                enabled: false,
                ..AutostartPhaseConfig::default()
            },
            work: AutostartPhaseConfig::default(),
        };
        assert!(!cfg.allows(AutostartPhase::Prep, "bug"));
        assert!(cfg.allows(AutostartPhase::Work, "bug"));
    }

    #[test]
    fn check_rejects_retired_boolean_form() {
        let mut findings = Vec::new();
        check(&Value::Bool(true), "runner.autostart", &mut findings);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].key, "runner.autostart");
        assert_eq!(findings[0].kind, FindingKind::InvalidValue);
    }

    #[test]
    fn check_rejects_unknown_top_level_and_phase_keys() {
        let mut findings = Vec::new();
        check(
            &yaml("enabled: true\nbuild: true\nwork: {enabled: true, epic: true}\n"),
            "runner.autostart",
            &mut findings,
        );
        let keys: Vec<(&str, FindingKind)> =
            findings.iter().map(|f| (f.key.as_str(), f.kind)).collect();
        assert_eq!(
            keys,
            [
                ("runner.autostart.build", FindingKind::UnknownKey),
                ("runner.autostart.work.epic", FindingKind::UnknownKey),
            ]
        );
    }

    #[test]
    fn check_rejects_non_boolean_leaf_values() {
        let mut findings = Vec::new();
        check(
            &yaml("enabled: 'yes'\nprep: {change: 1}\n"),
            "runner.autostart",
            &mut findings,
        );
        let keys: Vec<(&str, FindingKind)> =
            findings.iter().map(|f| (f.key.as_str(), f.kind)).collect();
        assert_eq!(
            keys,
            [
                ("runner.autostart.enabled", FindingKind::InvalidValue),
                ("runner.autostart.prep.change", FindingKind::InvalidValue),
            ]
        );
    }
}
