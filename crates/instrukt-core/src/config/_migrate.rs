//! One-way conversion of owned configuration: each document kind's schema
//! versions from its baseline into its current one.
use super::LayerKind;
use serde_yaml_ng::Value;

/// The global schema version that retired the archive preference: earlier
/// global documents may still carry `runner.archive_finished_after`.
const ARCHIVE_RETIRED: u64 = 10;

/// `value`, a document of `kind` at an older schema version, converted to its
/// kind's current version: the archive preference of an earlier global
/// document retired with destructive retention off, every other setting kept,
/// and the kind's version stamped.
pub(super) fn upcycle(mut value: Value, kind: LayerKind) -> Value {
    let from = value.get("schema_version").and_then(Value::as_u64);
    if kind == LayerKind::Global
        && let Some(from) = from
    {
        retire_archive_preference(&mut value, from);
    }
    if let Value::Mapping(map) = &mut value {
        map.insert(
            Value::String("schema_version".to_owned()),
            Value::Number(kind.current_schema_version().into()),
        );
    }
    value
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
        assert_eq!(upcycle(yaml(&text), LayerKind::Project), yaml(&text),);
    }

    #[test]
    fn a_schema_9_archive_preference_converts_to_retention_off() {
        let text = "schema_version: 9\nrunner:\n  runtime: t3\n  archive_finished_after: 14d\n";
        let upcycled = upcycle(yaml(text), LayerKind::Global);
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
        assert!(cfg.module_enabled(crate::config::Module::Todos).unwrap());
        assert_eq!(cfg.runner_runtime().unwrap().name(), "t3");
        assert!(cfg.llm_screening().unwrap().is_none());
        assert!(matches!(
            crate::config::inspect_global_screening(&home).unwrap(),
            crate::config::LlmAdmission::Unconfigured
        ));
        let upcycled = upcycle(yaml(&golden_v8), LayerKind::Global);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(GLOBAL_SCHEMA_VERSION)
        );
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
    }
}
