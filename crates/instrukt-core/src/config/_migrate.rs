//! One-way conversion of owned configuration: each document kind's schema
//! versions from its baseline into its current one.
use super::LayerKind;
use serde_yaml_ng::Value;

/// The global schema version that retired the archive preference: earlier
/// global documents may still carry `runner.archive_finished_after`.
const ARCHIVE_RETIRED: u64 = 10;

/// The global schema version that replaced polymorphic `runner.autostart`
/// (`bool | {<kind>: bool}`) with explicit `{enabled, prep, work}` controls.
const AUTOSTART_SPLIT_GLOBAL: u64 = 11;

/// The project schema version that replaced polymorphic `runner.autostart`
/// (`bool | {<kind>: bool}`) with explicit `{enabled, prep, work}` controls.
const AUTOSTART_SPLIT_PROJECT: u64 = 7;

/// The global schema version that retired `modules.events` and
/// `modules.blueprint` and restricted `modules.todos` to project layers.
const MODULES_CONSOLIDATED_GLOBAL: u64 = 13;

/// The project schema version that retired `modules.events` and
/// `modules.blueprint` (and their `requires` entries) and restricted
/// `modules.history` to the global layer.
const MODULES_CONSOLIDATED_PROJECT: u64 = 8;

/// The global schema version that switched capability-free `llm.<purpose>`
/// declarations (starting with `llm.screening`) from a single endpoint mapping
/// to a non-empty ordered list of endpoint mappings.
const LLM_ORDERED_LIST_GLOBAL: u64 = 18;

/// `value`, a document of `kind` at an older schema version, converted to its
/// kind's current version: the archive preference of an earlier global
/// document retired with destructive retention off, legacy `runner.autostart`
/// shapes converted to explicit `prep`/`work` controls (inheriting explicit
/// global kind settings when `kind == LayerKind::Project` and `global` is
/// supplied), retired/cross-layer `modules.*` and `requires` entries stripped,
/// legacy single-endpoint capability-free `llm.<purpose>` mappings wrapped in
/// a one-entry ordered list, every other setting kept, and the kind's version
/// stamped.
pub(super) fn upcycle(mut value: Value, kind: LayerKind, global: Option<&Value>) -> Value {
    let from = value.get("schema_version").and_then(Value::as_u64);
    if let Some(from) = from {
        if kind == LayerKind::Global {
            retire_archive_preference(&mut value, from);
        }
        migrate_autostart(&mut value, from, kind, global);
        migrate_modules(&mut value, from, kind);
        if kind == LayerKind::Global {
            migrate_llm_capability_free(&mut value, from);
        }
    }
    if let Value::Mapping(map) = &mut value {
        map.insert(
            Value::String("schema_version".to_owned()),
            Value::Number(kind.current_schema_version().into()),
        );
    }
    value
}

fn migrate_llm_capability_free(value: &mut Value, from: u64) {
    if from >= LLM_ORDERED_LIST_GLOBAL {
        return;
    }
    let Some(llm) = value.get_mut("llm").and_then(Value::as_mapping_mut) else {
        return;
    };
    for purpose in super::_llm::CAPABILITY_FREE_PURPOSES {
        if llm.get(purpose).is_some_and(Value::is_mapping) {
            let key = Value::String(purpose.to_owned());
            if let Some(mapping) = llm.remove(&key) {
                llm.insert(key, Value::Sequence(vec![mapping]));
            }
        }
    }
}

fn migrate_modules(value: &mut Value, from: u64, kind: LayerKind) {
    let strip_modules: &[&str] = match kind {
        LayerKind::Global if from < MODULES_CONSOLIDATED_GLOBAL => {
            &["events", "blueprint", "todos"]
        }
        LayerKind::Project if from < MODULES_CONSOLIDATED_PROJECT => {
            &["events", "blueprint", "history"]
        }
        _ => return,
    };
    let Some(root) = value.as_mapping_mut() else {
        return;
    };
    if let Some(modules) = root.get_mut("modules").and_then(Value::as_mapping_mut) {
        let mut removed = false;
        for key in strip_modules {
            if modules.remove(*key).is_some() {
                removed = true;
            }
        }
        if removed && modules.is_empty() {
            root.remove("modules");
        }
    }
    if kind == LayerKind::Project
        && let Some(requires) = root.get_mut("requires").and_then(Value::as_sequence_mut)
    {
        let before = requires.len();
        requires.retain(|item| !matches!(item.as_str(), Some("events" | "blueprint")));
        if requires.len() != before && requires.is_empty() {
            root.remove("requires");
        }
    }
}

fn migrate_autostart(value: &mut Value, from: u64, kind: LayerKind, global: Option<&Value>) {
    let needs_migration = match kind {
        LayerKind::Global => from < AUTOSTART_SPLIT_GLOBAL,
        LayerKind::Project => from < AUTOSTART_SPLIT_PROJECT,
        LayerKind::Company => false,
    };
    if !needs_migration {
        return;
    }
    let Some(runner) = value.get_mut("runner").and_then(Value::as_mapping_mut) else {
        return;
    };
    let key = Value::String("autostart".to_owned());
    let Some(old) = runner.remove(&key) else {
        return;
    };
    runner.insert(
        key,
        super::_autostart::migrate_legacy_for(old, kind, global),
    );
}

/// The upgrade diagnostic owed when an earlier global document enabled the
/// archive preference: it never becomes destructive retention.
pub(super) fn retention_notice(value: &Value, from: u64, kind: LayerKind) -> Option<String> {
    (kind == LayerKind::Global
        && from < ARCHIVE_RETIRED
        && value
            .get("runner")
            .and_then(|runner| runner.get("archive_finished_after"))
            .is_some_and(|old| old.as_str() != Some("off")))
    .then(super::_thread_retention::upgrade_notice)
}

fn retire_archive_preference(value: &mut Value, from: u64) {
    if let Some(notice) = retention_notice(value, from, LayerKind::Global) {
        tracing::warn!(event = "archive_preference_retired", notice);
    }
    if from < ARCHIVE_RETIRED
        && let Some(runner) = value.get_mut("runner").and_then(Value::as_mapping_mut)
    {
        let retired = runner.remove("archive_finished_after").is_some();
        if retired || runner.contains_key("purge_finished_after") {
            runner.insert("purge_finished_after".into(), "off".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{retention_notice, upcycle};
    use crate::config::{GLOBAL_SCHEMA_VERSION, LayerKind, PROJECT_SCHEMA_VERSION};
    use serde_yaml_ng::Value;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn a_project_schema_6_document_is_already_current() {
        let text = format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: p\nruntimes:\n  t3:\n    retire_thread: Archive it.\n"
        );
        assert_eq!(upcycle(yaml(&text), LayerKind::Project, None), yaml(&text),);
    }

    #[test]
    fn a_schema_9_archive_preference_converts_to_retention_off() {
        let text = "schema_version: 9\nrunner:\n  runtime: t3\n  archive_finished_after: 14d\n";
        let upcycled = upcycle(yaml(text), LayerKind::Global, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(GLOBAL_SCHEMA_VERSION)
        );
        assert!(upcycled["runner"].get("archive_finished_after").is_none());
        assert_eq!(
            upcycled["runner"]["purge_finished_after"].as_str(),
            Some("off")
        );
        assert!(retention_notice(&yaml(text), 9, LayerKind::Global).is_some());
    }

    #[test]
    fn golden_v8_global_document_migrates_to_current_with_destructive_retention_off() {
        crate::config::_runtime::install_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf())
            .opened(crate::home::Opening::Diagnostic);
        let recipient = age::x25519::Identity::generate().to_public().to_string();
        let golden_v8 = format!(
            "\
schema_version: 8
ticks: 'off'
modules:
  todos: true
  events: false
  history: true
runner:
  runtime: t3
  notify: echo notify
  archive_finished_after: 14d
github:
  api_url: https://api.github.com
backup:
  endpoint: https://s3.example.test
  region: auto
  bucket: machine-backups
  access_key_id: ${{BACKUP_KEY}}
  secret_access_key: ${{BACKUP_SECRET}}
  age_recipient: {recipient}
"
        );
        crate::fsx::atomic_write(&home.global_config(), golden_v8.as_bytes()).unwrap();
        let view = crate::config::inspect_layer(&home, &crate::config::Layer::Global).unwrap();
        assert_eq!(view.schema_version, Some(8));
        assert!(view.migration.as_deref().is_some_and(|migration| {
            migration.contains(&crate::config::_thread_retention::upgrade_notice())
        }));
        let pending = crate::config::machine_migration(&home).unwrap();
        assert_eq!(pending.documents().len(), 1);
        assert_eq!(
            pending.documents()[0].notice.as_deref(),
            Some(crate::config::_thread_retention::upgrade_notice().as_str())
        );
        let cfg = crate::config::Configuration::load_global(&home).unwrap();
        assert!(!cfg.ticks_enabled().unwrap());
        assert!(!cfg.module_enabled(crate::config::Module::Todos).unwrap());
        assert!(cfg.module_enabled(crate::config::Module::History).unwrap());
        assert_eq!(cfg.runner_runtime().unwrap().name(), "t3");
        assert!(cfg.llm_screening().unwrap().is_none());
        assert!(matches!(
            crate::config::inspect_global_screening(&home).unwrap(),
            crate::config::LlmAdmission::Unconfigured
        ));
        let upcycled = upcycle(yaml(&golden_v8), LayerKind::Global, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(GLOBAL_SCHEMA_VERSION)
        );
        assert!(upcycled["modules"].get("todos").is_none());
        assert!(upcycled["modules"].get("events").is_none());
        assert_eq!(upcycled["modules"]["history"].as_bool(), Some(true));
        assert!(upcycled["runner"].get("archive_finished_after").is_none());
        assert_eq!(
            upcycled["runner"]["purge_finished_after"].as_str(),
            Some("off")
        );
        assert_eq!(
            upcycled["backup"]["endpoint"].as_str(),
            Some("https://s3.example.test")
        );
        assert!(upcycled.get("llm").is_none());
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Global).is_empty());
    }

    #[test]
    fn v10_global_autostart_false_migrates_to_enabled_false() {
        let upcycled = upcycle(
            yaml("schema_version: 10\nrunner:\n  autostart: false\n"),
            LayerKind::Global,
            None,
        );
        assert_eq!(
            upcycled,
            yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  autostart:\n    enabled: false\n"
            ))
        );
    }

    #[test]
    fn v10_global_autostart_true_migrates_to_explicit_enabled_phases() {
        let upcycled = upcycle(
            yaml("schema_version: 10\nrunner:\n  autostart: true\n"),
            LayerKind::Global,
            None,
        );
        assert_eq!(
            upcycled,
            yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  autostart:\n    enabled: true\n    prep: {{enabled: true}}\n    work: {{enabled: true}}\n"
            ))
        );
    }

    #[test]
    fn v6_project_autostart_kind_map_migrates_preserving_enabled_kinds() {
        let upcycled = upcycle(
            yaml(
                "schema_version: 6\nproject: demo\nrunner:\n  autostart:\n    feature: true\n    bug: true\n",
            ),
            LayerKind::Project,
            None,
        );
        assert_eq!(
            upcycled,
            yaml(&format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nrunner:\n  autostart:\n    enabled: true\n    prep: {{enabled: true, feature: true, change: false, bug: true, task: false}}\n    work: {{enabled: true, feature: true, change: false, bug: true, task: false}}\n"
            ))
        );
    }

    #[test]
    fn v6_project_autostart_empty_map_migrates_to_disabled_phases() {
        let upcycled = upcycle(
            yaml("schema_version: 6\nproject: demo\nrunner:\n  autostart: {}\n"),
            LayerKind::Project,
            None,
        );
        assert_eq!(
            upcycled,
            yaml(&format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nrunner:\n  autostart:\n    enabled: false\n    prep: {{enabled: false, feature: false, change: false, bug: false, task: false}}\n    work: {{enabled: false, feature: false, change: false, bug: false, task: false}}\n"
            ))
        );
    }

    #[test]
    fn v6_project_without_autostart_keeps_autostart_absent() {
        let upcycled = upcycle(
            yaml("schema_version: 6\nproject: demo\nrunner:\n  runtime: t3\n"),
            LayerKind::Project,
            None,
        );
        assert!(upcycled["runner"].get("autostart").is_none());
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(PROJECT_SCHEMA_VERSION)
        );
    }

    #[test]
    fn v10_global_autostart_with_non_boolean_map_value_stays_untouched_for_validation() {
        let doc = yaml("schema_version: 10\nrunner:\n  autostart:\n    feature: 'yes'\n");
        let upcycled = upcycle(doc, LayerKind::Global, None);
        assert_eq!(
            upcycled["runner"]["autostart"]["feature"].as_str(),
            Some("yes")
        );
        assert!(!crate::config::_schema::check(&upcycled, LayerKind::Global).is_empty());
    }

    #[test]
    fn v6_project_autostart_unknown_boolean_key_stays_untouched_and_fails_validation() {
        let upcycled = upcycle(
            yaml("schema_version: 6\nproject: demo\nrunner:\n  autostart:\n    features: true\n"),
            LayerKind::Project,
            None,
        );
        assert_eq!(upcycled["runner"]["autostart"], yaml("features: true\n"));
        let findings = crate::config::_schema::check(&upcycled, LayerKind::Project);
        let keys: Vec<(&str, crate::config::FindingKind)> =
            findings.iter().map(|f| (f.key.as_str(), f.kind)).collect();
        assert_eq!(
            keys,
            [(
                "runner.autostart.features",
                crate::config::FindingKind::UnknownKey
            )]
        );
    }

    #[test]
    fn v10_global_autostart_mixed_known_and_unknown_keys_stay_untouched_and_fail_validation() {
        let upcycled = upcycle(
            yaml(
                "schema_version: 10\nrunner:\n  autostart:\n    feature: true\n    extra: false\n",
            ),
            LayerKind::Global,
            None,
        );
        assert_eq!(
            upcycled["runner"]["autostart"],
            yaml("feature: true\nextra: false\n"),
        );
        let findings = crate::config::_schema::check(&upcycled, LayerKind::Global);
        let keys: Vec<(&str, crate::config::FindingKind)> =
            findings.iter().map(|f| (f.key.as_str(), f.kind)).collect();
        assert_eq!(
            keys,
            [
                (
                    "runner.autostart.feature",
                    crate::config::FindingKind::UnknownKey
                ),
                (
                    "runner.autostart.extra",
                    crate::config::FindingKind::UnknownKey
                ),
            ]
        );
    }

    #[test]
    fn v6_project_autostart_current_enabled_key_stays_untouched_without_flipping_false() {
        let upcycled = upcycle(
            yaml("schema_version: 6\nproject: demo\nrunner:\n  autostart:\n    enabled: true\n"),
            LayerKind::Project,
            None,
        );
        assert_eq!(upcycled["runner"]["autostart"], yaml("enabled: true\n"));
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Project).is_empty());
    }

    #[test]
    fn v10_global_autostart_mixed_enabled_and_legacy_kind_stays_untouched_and_fails_validation() {
        let upcycled = upcycle(
            yaml(
                "schema_version: 10\nrunner:\n  autostart:\n    enabled: true\n    feature: true\n",
            ),
            LayerKind::Global,
            None,
        );
        assert_eq!(
            upcycled["runner"]["autostart"],
            yaml("enabled: true\nfeature: true\n"),
        );
        let findings = crate::config::_schema::check(&upcycled, LayerKind::Global);
        let keys: Vec<(&str, crate::config::FindingKind)> =
            findings.iter().map(|f| (f.key.as_str(), f.kind)).collect();
        assert_eq!(
            keys,
            [(
                "runner.autostart.feature",
                crate::config::FindingKind::UnknownKey
            )]
        );
    }

    #[test]
    fn v6_project_kind_map_over_legacy_global_kind_map_preserves_inherited_kinds() {
        let global = upcycle(
            yaml("schema_version: 10\nrunner:\n  autostart:\n    feature: true\n"),
            LayerKind::Global,
            None,
        );
        let project = upcycle(
            yaml("schema_version: 6\nproject: demo\nrunner:\n  autostart:\n    bug: true\n"),
            LayerKind::Project,
            Some(&global),
        );
        assert!(
            project["runner"]["autostart"]["prep"]
                .get("feature")
                .is_none()
        );
        assert!(
            project["runner"]["autostart"]["work"]
                .get("feature")
                .is_none()
        );
        let effective =
            crate::config::_effective::effective_value(Some(&global), Some(&project)).unwrap();
        let cfg = crate::config::_autostart::from_effective(
            effective.get("runner").and_then(|r| r.get("autostart")),
        )
        .unwrap();
        assert!(cfg.allows(crate::config::AutostartPhase::Prep, "feature"));
        assert!(cfg.allows(crate::config::AutostartPhase::Prep, "bug"));
        assert!(!cfg.allows(crate::config::AutostartPhase::Prep, "change"));
        assert!(!cfg.allows(crate::config::AutostartPhase::Prep, "task"));
        assert!(cfg.allows(crate::config::AutostartPhase::Work, "feature"));
        assert!(cfg.allows(crate::config::AutostartPhase::Work, "bug"));
    }

    #[test]
    fn v6_project_false_override_over_legacy_global_kind_map_keeps_other_inherited_kinds() {
        let global = upcycle(
            yaml("schema_version: 10\nrunner:\n  autostart:\n    feature: true\n    bug: true\n"),
            LayerKind::Global,
            None,
        );
        let project = upcycle(
            yaml("schema_version: 6\nproject: demo\nrunner:\n  autostart:\n    bug: false\n"),
            LayerKind::Project,
            Some(&global),
        );
        assert!(project["runner"]["autostart"].get("enabled").is_none());
        assert!(
            project["runner"]["autostart"]["prep"]
                .get("feature")
                .is_none()
        );
        let effective =
            crate::config::_effective::effective_value(Some(&global), Some(&project)).unwrap();
        let cfg = crate::config::_autostart::from_effective(
            effective.get("runner").and_then(|r| r.get("autostart")),
        )
        .unwrap();
        assert!(cfg.allows(crate::config::AutostartPhase::Prep, "feature"));
        assert!(!cfg.allows(crate::config::AutostartPhase::Prep, "bug"));
        assert!(cfg.allows(crate::config::AutostartPhase::Work, "feature"));
        assert!(!cfg.allows(crate::config::AutostartPhase::Work, "bug"));
    }

    #[test]
    fn v6_project_kind_map_over_legacy_global_bool_true_enables_only_listed_kinds() {
        let global = upcycle(
            yaml("schema_version: 10\nrunner:\n  autostart: true\n"),
            LayerKind::Global,
            None,
        );
        let project = upcycle(
            yaml("schema_version: 6\nproject: demo\nrunner:\n  autostart:\n    bug: true\n"),
            LayerKind::Project,
            Some(&global),
        );
        let effective =
            crate::config::_effective::effective_value(Some(&global), Some(&project)).unwrap();
        let cfg = crate::config::_autostart::from_effective(
            effective.get("runner").and_then(|r| r.get("autostart")),
        )
        .unwrap();
        assert!(!cfg.allows(crate::config::AutostartPhase::Prep, "feature"));
        assert!(!cfg.allows(crate::config::AutostartPhase::Prep, "change"));
        assert!(cfg.allows(crate::config::AutostartPhase::Prep, "bug"));
        assert!(!cfg.allows(crate::config::AutostartPhase::Prep, "task"));
    }

    #[test]
    fn v6_project_bool_true_over_legacy_global_kind_map_enables_every_kind() {
        let global = upcycle(
            yaml("schema_version: 10\nrunner:\n  autostart:\n    feature: true\n"),
            LayerKind::Global,
            None,
        );
        let project = upcycle(
            yaml("schema_version: 6\nproject: demo\nrunner:\n  autostart: true\n"),
            LayerKind::Project,
            Some(&global),
        );
        let effective =
            crate::config::_effective::effective_value(Some(&global), Some(&project)).unwrap();
        let cfg = crate::config::_autostart::from_effective(
            effective.get("runner").and_then(|r| r.get("autostart")),
        )
        .unwrap();
        for kind in ["feature", "change", "bug", "task"] {
            assert!(cfg.allows(crate::config::AutostartPhase::Prep, kind));
            assert!(cfg.allows(crate::config::AutostartPhase::Work, kind));
        }
    }

    #[test]
    fn golden_v11_global_document_migrates_losslessly_to_v12_with_default_stable_channel() {
        crate::config::_runtime::install_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf())
            .opened(crate::home::Opening::Diagnostic);
        let golden_v11 = "\
schema_version: 11
ticks: 'on'
modules:
  todos: false
  events: true
  history: true
runner:
  runtime: t3
  notify: 'off'
  autostart:
    enabled: true
    prep: {enabled: true}
    work: {enabled: false}
github:
  api_url: https://api.github.com
";
        crate::fsx::atomic_write(&home.global_config(), golden_v11.as_bytes()).unwrap();
        let upcycled = upcycle(yaml(golden_v11), LayerKind::Global, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(GLOBAL_SCHEMA_VERSION)
        );
        assert!(upcycled.get("channel").is_none());
        assert!(upcycled["modules"].get("events").is_none());
        assert!(upcycled["modules"].get("todos").is_none());
        assert_eq!(upcycled["modules"]["history"].as_bool(), Some(true));
        assert_eq!(
            upcycled["runner"]["autostart"]["work"]["enabled"].as_bool(),
            Some(false)
        );
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Global).is_empty());
        let cfg = crate::config::Configuration::load_global(&home).unwrap();
        assert_eq!(
            cfg.release_channel().unwrap(),
            crate::config::ReleaseChannel::Stable
        );
        assert!(cfg.runner_runtime_configured().unwrap());
        assert!(cfg.module_enabled(crate::config::Module::History).unwrap());
    }

    #[test]
    fn golden_v12_global_document_strips_retired_and_project_only_modules_preserving_history() {
        let golden_v12 = "\
schema_version: 12
modules:
  events: true
  blueprint: false
  todos: false
  history: false
runner:
  runtime: t3
";
        let upcycled = upcycle(yaml(golden_v12), LayerKind::Global, None);
        assert_eq!(
            upcycled,
            yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules:\n  history: false\nrunner:\n  runtime: t3\n"
            ))
        );
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Global).is_empty());

        let only_stripped = "\
schema_version: 12
modules:
  events: false
  blueprint: true
  todos: true
ticks: 'off'
";
        let pruned = upcycle(yaml(only_stripped), LayerKind::Global, None);
        assert_eq!(
            pruned,
            yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nticks: 'off'\n"
            ))
        );
        assert!(crate::config::_schema::check(&pruned, LayerKind::Global).is_empty());
    }

    #[test]
    fn golden_v7_project_document_strips_retired_and_global_only_modules_and_requires() {
        let golden_v7 = "\
schema_version: 7
project: demo
modules:
  events: true
  blueprint: true
  history: false
  todos: false
requires:
  - events
  - blueprint
  - todos
";
        let upcycled = upcycle(yaml(golden_v7), LayerKind::Project, None);
        assert_eq!(
            upcycled,
            yaml(&format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: false\nrequires:\n  - todos\n"
            ))
        );
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Project).is_empty());

        let only_stripped = "\
schema_version: 7
project: docs-only
modules:
  events: true
  blueprint: false
  history: true
requires:
  - events
  - blueprint
";
        let pruned = upcycle(yaml(only_stripped), LayerKind::Project, None);
        assert_eq!(
            pruned,
            yaml(&format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: docs-only\n"
            ))
        );
        assert!(crate::config::_schema::check(&pruned, LayerKind::Project).is_empty());
    }

    #[test]
    fn golden_v13_global_and_v8_project_documents_upcycle_losslessly_with_sign_off_off() {
        crate::config::_runtime::install_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf())
            .opened(crate::home::Opening::Diagnostic);
        let golden_v13_global = "\
schema_version: 13
ticks: 'on'
modules:
  history: true
runner:
  runtime: t3
  autostart:
    enabled: true
    prep: {enabled: true}
    work: {enabled: false}
";
        let golden_v8_project = "\
schema_version: 8
project: demo
modules:
  todos: true
workflow:
  domain: sdlc
github:
  approvers: [alice]
";
        let upcycled_global = upcycle(yaml(golden_v13_global), LayerKind::Global, None);
        assert_eq!(
            upcycled_global["schema_version"].as_u64(),
            Some(GLOBAL_SCHEMA_VERSION)
        );
        assert_eq!(upcycled_global["modules"]["history"].as_bool(), Some(true));
        assert!(upcycled_global.get("workflow").is_none());
        assert!(crate::config::_schema::check(&upcycled_global, LayerKind::Global).is_empty());

        let upcycled_project = upcycle(
            yaml(golden_v8_project),
            LayerKind::Project,
            Some(&upcycled_global),
        );
        assert_eq!(
            upcycled_project["schema_version"].as_u64(),
            Some(PROJECT_SCHEMA_VERSION)
        );
        assert_eq!(
            upcycled_project["workflow"]["domain"].as_str(),
            Some("sdlc")
        );
        assert!(
            upcycled_project["workflow"]
                .get("irreversible_sign_off")
                .is_none()
        );
        assert!(crate::config::_schema::check(&upcycled_project, LayerKind::Project).is_empty());

        let cfg = crate::config::Configuration::from_layers(
            &home,
            Some(upcycled_global),
            Some((dir.path().to_path_buf(), upcycled_project)),
        )
        .unwrap();
        assert!(!cfg.workflow_irreversible_sign_off().unwrap());
        assert_eq!(cfg.github_approvers().unwrap(), vec!["alice"]);
    }

    #[test]
    fn golden_v7_company_without_connectors_converts_cleanly_to_v8() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf());
        let company = crate::ids::ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        let golden_v7 = "\
schema_version: 7
company: acme
members:
  alex:
    name: Alex
    email: alex@acme.test
mcp:
  linear:
    url: https://mcp.linear.app/mcp
    description: Issue tracking
";
        let path = company_dir.join(crate::config::COMPANY_DOCUMENT);
        std::fs::write(&path, golden_v7).unwrap();

        let upcycled = upcycle(yaml(golden_v7), LayerKind::Company, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(crate::config::COMPANY_SCHEMA_VERSION)
        );
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Company).is_empty());

        // Read-only load converts in memory without writing to disk.
        let loaded = crate::config::Configuration::load_company(&home, &company).unwrap();
        assert!(
            loaded
                .members()
                .unwrap()
                .by_email("alex@acme.test")
                .is_some()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), golden_v7);

        // Pre-commit helper converts and returns v8 bytes.
        let converted =
            crate::config::converted_company_document(&company_dir, golden_v7.as_bytes())
                .unwrap()
                .expect("v7 converts to v8");
        insta::assert_snapshot!(String::from_utf8(converted).unwrap(), @r"
        schema_version: 8
        company: acme
        members:
          alex:
            name: Alex
            email: alex@acme.test
        mcp:
          linear:
            url: https://mcp.linear.app/mcp
            description: Issue tracking
        ");
    }

    #[test]
    fn golden_v7_company_with_connector_lacking_handle_fails_closed_leaving_source_intact() {
        crate::config::_connectors::install_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf());
        let company = crate::ids::ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        let golden_v7 = "\
schema_version: 7
company: acme
connectors:
  slack:
    app_token: '${SLACK_APP}'
    bot_token: '${SLACK_BOT}'
";
        let path = company_dir.join(crate::config::COMPANY_DOCUMENT);
        std::fs::write(&path, golden_v7).unwrap();

        let err = crate::config::converted_company_document(&company_dir, golden_v7.as_bytes())
            .unwrap_err();
        assert!(matches!(err, crate::config::ConfigError::Invalid(_)));
        insta::assert_snapshot!(
            err.to_string().replace(path.to_str().unwrap(), "[COMPANY]"),
            @r"
        refused; nothing was written:
        [COMPANY]: connectors.slack.handle: missing; the channel handle people address for this connector (for example `@office`)
        "
        );

        let migrate_err =
            crate::config::migrate(&home, &crate::config::Layer::company(company)).unwrap_err();
        assert!(matches!(
            migrate_err,
            crate::config::ConfigError::Invalid(_)
        ));
        insta::assert_snapshot!(
            migrate_err.to_string().replace(path.to_str().unwrap(), "[COMPANY]"),
            @r"
        refused; nothing was written:
        [COMPANY]: connectors.slack.handle: missing; the channel handle people address for this connector (for example `@office`)
        "
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), golden_v7);
    }

    fn assert_v14_global_migrates_to_v15(notify_line: &str, expected: crate::config::Notify) {
        crate::config::_runtime::install_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf())
            .opened(crate::home::Opening::Diagnostic);
        let golden_v14 = format!("schema_version: 14\nrunner:\n  runtime: t3\n{notify_line}");
        crate::fsx::atomic_write(&home.global_config(), golden_v14.as_bytes()).unwrap();
        let upcycled = upcycle(yaml(&golden_v14), LayerKind::Global, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(GLOBAL_SCHEMA_VERSION)
        );
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Global).is_empty());
        let loaded = crate::config::Configuration::load_global(&home).unwrap();
        assert_eq!(loaded.runner_notify().unwrap(), expected);
    }

    #[test]
    fn golden_v14_global_without_notify_migrates_to_v15() {
        assert_v14_global_migrates_to_v15("", crate::config::Notify::RuntimeDefault);
    }

    #[test]
    fn golden_v14_global_with_off_notify_migrates_to_v15() {
        assert_v14_global_migrates_to_v15("  notify: 'off'\n", crate::config::Notify::Off);
    }

    #[test]
    fn golden_v14_global_with_command_notify_migrates_to_v15() {
        assert_v14_global_migrates_to_v15(
            "  notify: echo alert\n",
            crate::config::Notify::Command("echo alert".into()),
        );
    }

    #[test]
    fn golden_v15_global_migrates_to_v16_preserving_settings_and_defaulting_runner_sweep()
    -> Result<(), Box<dyn std::error::Error>> {
        let golden_v15 = "\
schema_version: 15
channel: edge
modules:
  history: false
runner:
  runtime: t3
  notify: 'echo notify'
  autostart:
    enabled: true
";
        let upcycled = upcycle(yaml(golden_v15), LayerKind::Global, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(GLOBAL_SCHEMA_VERSION)
        );
        assert_eq!(upcycled["channel"].as_str(), Some("edge"));
        assert_eq!(upcycled["modules"]["history"].as_bool(), Some(false));
        assert_eq!(upcycled["runner"]["runtime"].as_str(), Some("t3"));
        assert_eq!(upcycled["runner"]["notify"].as_str(), Some("echo notify"));
        assert_eq!(
            upcycled["runner"]["autostart"]["enabled"].as_bool(),
            Some(true)
        );
        assert!(
            upcycled["runner"].get("sweep").is_none(),
            "omitted runner.sweep remains absent in migrated YAML"
        );
        let findings = crate::config::_schema::check(&upcycled, LayerKind::Global);
        assert!(findings.is_empty(), "unexpected findings: {findings:?}");

        let home = crate::home::Home::at_user_home("/unused".into());
        let effective = crate::config::Configuration::from_layers(&home, Some(upcycled), None)?;
        assert_eq!(effective.runner_sweep()?, crate::config::DEFAULT_SWEEP);
        Ok(())
    }
    #[test]
    fn golden_v16_global_migrates_to_current_preserving_settings_and_defaulting_disk_headroom()
    -> Result<(), Box<dyn std::error::Error>> {
        let golden_v16 = "\
schema_version: 16
channel: edge
modules:
  history: false
runner:
  runtime: t3
  notify: 'echo notify'
  sweep: 15m
  autostart:
    enabled: true
";
        let upcycled = upcycle(yaml(golden_v16), LayerKind::Global, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(GLOBAL_SCHEMA_VERSION)
        );
        assert_eq!(upcycled["channel"].as_str(), Some("edge"));
        assert_eq!(upcycled["modules"]["history"].as_bool(), Some(false));
        assert_eq!(upcycled["runner"]["runtime"].as_str(), Some("t3"));
        assert_eq!(upcycled["runner"]["notify"].as_str(), Some("echo notify"));
        assert_eq!(upcycled["runner"]["sweep"].as_str(), Some("15m"));
        assert_eq!(
            upcycled["runner"]["autostart"]["enabled"].as_bool(),
            Some(true)
        );
        assert!(
            upcycled["runner"].get("disk_headroom_floor").is_none(),
            "omitted runner.disk_headroom_floor remains absent in migrated YAML"
        );
        let findings = crate::config::_schema::check(&upcycled, LayerKind::Global);
        assert!(findings.is_empty(), "unexpected findings: {findings:?}");

        // Idempotent when upcycled again.
        let second = upcycle(upcycled.clone(), LayerKind::Global, None);
        assert_eq!(second, upcycled);

        let home = crate::home::Home::at_user_home("/unused".into());
        let effective = crate::config::Configuration::from_layers(&home, Some(upcycled), None)?;
        assert_eq!(
            effective.runner_disk_headroom()?,
            crate::config::DiskHeadroomThresholds::default()
        );
        Ok(())
    }

    #[test]
    fn golden_v17_global_screening_mapping_migrates_to_ordered_list()
    -> Result<(), Box<dyn std::error::Error>> {
        crate::config::_runtime::install_fixture();
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new())?;
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf())
            .opened(crate::home::Opening::Diagnostic);
        crate::config::set_secret(&home, "SCREENING_TOKEN", "sk-golden-secret-synth")?;

        let golden_v17 = "\
schema_version: 17
channel: edge
modules:
  history: false
runner:
  runtime: t3
  disk_headroom_floor: 42
llm:
  screening:
    url: https://screening.example.test/v1
    model: plain-screener
    api_key: '${SCREENING_TOKEN}'
    timeout: 30
  transcription:
    url: http://127.0.0.1:8000/v1
    model: whisper-local
    timeout: 90
";
        let expected_current = format!(
            "\
schema_version: {GLOBAL_SCHEMA_VERSION}
channel: edge
modules:
  history: false
runner:
  runtime: t3
  disk_headroom_floor: 42
llm:
  screening:
    - url: https://screening.example.test/v1
      model: plain-screener
      api_key: '${{SCREENING_TOKEN}}'
      timeout: 30
  transcription:
    url: http://127.0.0.1:8000/v1
    model: whisper-local
    timeout: 90
"
        );
        crate::fsx::atomic_write(&home.global_config(), golden_v17.as_bytes())?;

        let view = crate::config::inspect_layer(&home, &crate::config::Layer::Global)?;
        assert_eq!(view.schema_version, Some(17));
        assert_eq!(
            view.value.as_ref(),
            Some(&yaml(&expected_current)),
            "in-memory diagnostic conversion must wrap llm.screening into a one-entry list without resolving secrets"
        );
        // Diagnostic read leaves source bytes untouched on disk.
        assert_eq!(std::fs::read_to_string(home.global_config())?, golden_v17);

        let pending = crate::config::machine_migration(&home)?;
        assert_eq!(pending.documents().len(), 1);
        assert_eq!(pending.documents()[0].from, 17);
        assert_eq!(pending.documents()[0].to, GLOBAL_SCHEMA_VERSION);

        let upcycled = upcycle(yaml(golden_v17), LayerKind::Global, None);
        assert_eq!(upcycled, yaml(&expected_current));
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Global).is_empty());

        let admission = crate::config::inspect_global_screening(&home)?;
        let crate::config::LlmAdmission::Admitted(endpoints) = admission else {
            panic!("migrated screening endpoint must admit cleanly, got {admission:?}");
        };
        assert_eq!(endpoints.len(), 1);
        assert_eq!(
            endpoints.as_slice()[0].url.as_str(),
            "https://screening.example.test/v1"
        );
        assert_eq!(endpoints.as_slice()[0].model, "plain-screener");
        assert_eq!(
            endpoints.as_slice()[0].timeout,
            std::time::Duration::from_secs(30)
        );
        assert_eq!(
            endpoints.as_slice()[0].api_key.as_ref().map(|s| s.expose()),
            Some("sk-golden-secret-synth")
        );

        // Apply migration through the production MachineMigration boundary, verify
        // persisted YAML keeps secret reference unexpanded and preserves disk_headroom_floor,
        // and a second migration pass reports nothing pending.
        let write_home = home.opened(crate::home::Opening::Boundary);
        let mut applied = Vec::new();
        pending.apply(&write_home, |doc| applied.push((doc.from, doc.to)))?;
        assert_eq!(applied, vec![(17, GLOBAL_SCHEMA_VERSION)]);
        let persisted = std::fs::read_to_string(write_home.global_config())?;
        assert!(!persisted.contains("sk-golden-secret-synth"));
        assert_eq!(yaml(&persisted), yaml(&expected_current));
        assert!(
            crate::config::machine_migration(&write_home)?
                .documents()
                .is_empty()
        );
        // Post-migration ordinary Read opening admits cleanly with no migration needed.
        let read_home = home.opened(crate::home::Opening::Read);
        assert!(matches!(
            crate::config::inspect_global_screening(&read_home)?,
            crate::config::LlmAdmission::Admitted(_)
        ));
        Ok(())
    }

    #[test]
    fn golden_v18_global_migrates_to_v19_preserving_settings_with_contribution_hosts_absent()
    -> Result<(), Box<dyn std::error::Error>> {
        crate::config::_runtime::install_fixture();
        let dir = tempfile::tempdir()?;
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf())
            .opened(crate::home::Opening::Diagnostic);
        let golden_v18 = "\
schema_version: 18
channel: stable
modules:
  history: true
runner:
  runtime: t3
  sweep: 10m
  autostart:
    enabled: true
    prep: {enabled: true}
    work: {enabled: false}
github:
  api_url: https://api.github.com
";
        crate::fsx::atomic_write(&home.global_config(), golden_v18.as_bytes())?;
        let upcycled = upcycle(yaml(golden_v18), LayerKind::Global, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(GLOBAL_SCHEMA_VERSION)
        );
        assert_eq!(upcycled["channel"].as_str(), Some("stable"));
        assert_eq!(upcycled["modules"]["history"].as_bool(), Some(true));
        assert_eq!(upcycled["runner"]["sweep"].as_str(), Some("10m"));
        assert!(
            upcycled["runner"].get("contribution_hosts").is_none(),
            "omitted runner.contribution_hosts must remain absent after conversion"
        );
        let findings = crate::config::_schema::check(&upcycled, LayerKind::Global);
        assert!(findings.is_empty(), "unexpected findings: {findings:?}");

        let loaded = crate::config::Configuration::load_global(&home)?;
        assert!(loaded.contribution_hosts()?.is_empty());
        assert!(loaded.contribution_bar()?.is_none());
        assert_eq!(std::fs::read_to_string(home.global_config())?, golden_v18);
        assert_eq!(
            upcycle(upcycled.clone(), LayerKind::Global, None),
            upcycled,
            "already-current global document stays unchanged"
        );
        Ok(())
    }

    #[test]
    fn golden_v9_project_migrates_to_v10_preserving_settings_with_intake_off()
    -> Result<(), Box<dyn std::error::Error>> {
        crate::config::_runtime::install_fixture();
        let dir = tempfile::tempdir()?;
        let home = crate::home::Home::at_user_home(dir.path().join("home"))
            .opened(crate::home::Opening::Diagnostic);
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo)?;
        let golden_v9 = "\
schema_version: 9
project: demo
modules:
  todos: true
github:
  repository: acme/demo
  approvers: [alice]
workflow:
  domain: sdlc
  irreversible_sign_off: false
review:
  automatic: false
";
        let project_path = repo.join(crate::config::CONFIG_FILE_NAME);
        std::fs::write(&project_path, golden_v9)?;
        let upcycled = upcycle(yaml(golden_v9), LayerKind::Project, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(PROJECT_SCHEMA_VERSION)
        );
        assert_eq!(upcycled["project"].as_str(), Some("demo"));
        assert_eq!(upcycled["github"]["repository"].as_str(), Some("acme/demo"));
        assert!(
            upcycled["github"].get("contribution_bar").is_none(),
            "omitted github.contribution_bar must remain absent after conversion"
        );
        let findings = crate::config::_schema::check(&upcycled, LayerKind::Project);
        assert!(findings.is_empty(), "unexpected findings: {findings:?}");

        // Read-only load converts in memory without touching the committed file.
        let loaded = crate::config::Configuration::load(&home, Some(&repo))?;
        assert!(loaded.contribution_bar()?.is_none());
        assert_eq!(loaded.github_repository()?, Some("acme/demo"));
        assert_eq!(std::fs::read_to_string(&project_path)?, golden_v9);
        assert_eq!(
            upcycle(upcycled.clone(), LayerKind::Project, None),
            upcycled,
            "already-current project document stays unchanged"
        );
        Ok(())
    }
}
