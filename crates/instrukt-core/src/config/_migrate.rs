//! One-way conversion of owned configuration: each document kind's schema
//! versions from its baseline into its current one.
use super::LayerKind;
use serde_yaml_ng::Value;

/// The global schema version that switched capability-free `llm.<purpose>`
/// declarations (starting with `llm.screening`) from a single endpoint mapping
/// to a non-empty ordered list of endpoint mappings.
const LLM_ORDERED_LIST_GLOBAL: u64 = 18;

/// The global schema version that switched `ingress.tunnel` from Docker
/// container supervision to native service-manager supervision of `cloudflared`,
/// retiring `ingress.tunnel.image`.
const TUNNEL_NATIVE_SERVICE_GLOBAL: u64 = 19;

/// `value`, a document of `kind` at an older schema version (at or above the
/// kind's baseline), converted to its kind's current version: legacy
/// single-endpoint capability-free `llm.<purpose>` mappings wrapped in a
/// one-entry ordered list, retired `ingress.tunnel.image` stripped, every other
/// setting kept, and the kind's version stamped.
pub(super) fn upcycle(mut value: Value, kind: LayerKind, _global: Option<&Value>) -> Value {
    let from = value.get("schema_version").and_then(Value::as_u64);
    if let Some(from) = from
        && kind == LayerKind::Global
    {
        migrate_llm_capability_free(&mut value, from);
        migrate_retire_tunnel_image(&mut value, from);
    }
    if let Value::Mapping(map) = &mut value {
        map.insert(
            Value::String("schema_version".to_owned()),
            Value::Number(kind.current_schema_version().into()),
        );
    }
    value
}

fn migrate_retire_tunnel_image(value: &mut Value, from: u64) {
    if from >= TUNNEL_NATIVE_SERVICE_GLOBAL {
        return;
    }
    let Some(tunnel) = value
        .get_mut("ingress")
        .and_then(Value::as_mapping_mut)
        .and_then(|ingress| ingress.get_mut("tunnel"))
        .and_then(Value::as_mapping_mut)
    else {
        return;
    };
    tunnel.remove(Value::String("image".to_owned()));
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

#[cfg(test)]
mod tests {
    use super::upcycle;
    use crate::config::{
        COMPANY_SCHEMA_VERSION, ConfigError, GLOBAL_SCHEMA_VERSION, Layer, LayerKind,
        PROJECT_SCHEMA_VERSION,
    };
    use serde_yaml_ng::Value;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn a_current_project_document_is_unchanged() {
        let text = format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: p\nruntimes:\n  t3:\n    retire_thread: Archive it.\n"
        );
        assert_eq!(upcycle(yaml(&text), LayerKind::Project, None), yaml(&text));
    }

    #[test]
    fn golden_v8_project_migrates_to_v9_preserving_settings() {
        let v8 = "schema_version: 8\nproject: demo\nmodules:\n  todos: false\nworkflow:\n  domain: sdlc\n";
        let upcycled = upcycle(yaml(v8), LayerKind::Project, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(PROJECT_SCHEMA_VERSION)
        );
        assert_eq!(upcycled["workflow"]["domain"].as_str(), Some("sdlc"));
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Project).is_empty());
    }

    #[test]
    fn pre_baseline_documents_fail_closed_with_upgrade_guidance() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(home.global_config(), "schema_version: 16\nticks: off\n").unwrap();
        let err = crate::config::inspect_layer(&home, &Layer::Global).unwrap_err();
        assert!(matches!(
            err,
            ConfigError::UnsupportedSchema {
                found: 16,
                baseline: 17,
                ..
            }
        ));
        assert!(err.to_string().contains("UPGRADING.md"), "{err}");

        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(
            repo.join(crate::config::CONFIG_FILE_NAME),
            "schema_version: 7\nproject: demo\n",
        )
        .unwrap();
        let proj_err = crate::config::inspect_layer(&home, &Layer::Project(repo)).unwrap_err();
        assert!(matches!(
            proj_err,
            ConfigError::UnsupportedSchema {
                found: 7,
                baseline: 8,
                ..
            }
        ));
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
            Some(COMPANY_SCHEMA_VERSION)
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

        // Pre-commit helper converts and returns current company schema bytes.
        let converted =
            crate::config::converted_company_document(&company_dir, golden_v7.as_bytes())
                .unwrap()
                .expect("v7 converts to current company schema");
        insta::assert_snapshot!(String::from_utf8(converted).unwrap(), @r"
        schema_version: 12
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

        // v8 company document also converts cleanly to v9 without requiring jailed_runtime.
        let golden_v8 = "schema_version: 8\ncompany: acme\n";
        let upcycled_v8 = upcycle(yaml(golden_v8), LayerKind::Company, None);
        assert_eq!(
            upcycled_v8["schema_version"].as_u64(),
            Some(COMPANY_SCHEMA_VERSION)
        );
        assert!(crate::config::_schema::check(&upcycled_v8, LayerKind::Company).is_empty());
    }

    #[test]
    fn golden_v8_company_migrates_to_v9_preserving_settings() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf());
        let company = crate::ids::ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        let golden_v8 = "\
schema_version: 8
company: acme
timezone: Europe/Lisbon
members:
  alex:
    name: Alex
    email: alex@acme.test
";
        let path = company_dir.join(crate::config::COMPANY_DOCUMENT);
        std::fs::write(&path, golden_v8).unwrap();

        let upcycled = upcycle(yaml(golden_v8), LayerKind::Company, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(COMPANY_SCHEMA_VERSION)
        );
        assert_eq!(upcycled["timezone"].as_str(), Some("Europe/Lisbon"));
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Company).is_empty());

        let converted =
            crate::config::converted_company_document(&company_dir, golden_v8.as_bytes())
                .unwrap()
                .expect("v8 converts to v9");
        assert!(
            String::from_utf8(converted)
                .unwrap()
                .starts_with(&format!("schema_version: {COMPANY_SCHEMA_VERSION}\n"))
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), golden_v8);
    }

    #[test]
    fn golden_v10_company_migrates_to_v11_preserving_jailed_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf());
        let company = crate::ids::ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        let golden_v10 = "\
schema_version: 10
company: acme
jailed_runtime:
  candidates:
    - provider: openrouter
      model: google/gemini-2.5-flash
      api_key: '${OPENROUTER_API_KEY}'
";
        let path = company_dir.join(crate::config::COMPANY_DOCUMENT);
        std::fs::write(&path, golden_v10).unwrap();

        let upcycled = upcycle(yaml(golden_v10), LayerKind::Company, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(COMPANY_SCHEMA_VERSION)
        );
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Company).is_empty());

        let loaded = crate::config::Configuration::load_company(&home, &company).unwrap();
        assert!(loaded.jailed_runtime().unwrap().is_some());
        assert_eq!(
            loaded.helpdesk().unwrap(),
            crate::config::HelpdeskConfig::default()
        );
    }

    #[test]
    fn golden_v11_company_migrates_to_v12_preserving_helpdesk_retention() {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf());
        let company = crate::ids::ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        let golden_v11 = "\
schema_version: 11
company: acme
helpdesk:
  retention:
    conversations: 60d
    tool_steps: 14d
    verified_links: 365d
";
        let path = company_dir.join(crate::config::COMPANY_DOCUMENT);
        std::fs::write(&path, golden_v11).unwrap();

        let upcycled = upcycle(yaml(golden_v11), LayerKind::Company, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(COMPANY_SCHEMA_VERSION)
        );
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Company).is_empty());

        let loaded = crate::config::Configuration::load_company(&home, &company).unwrap();
        let hd = loaded.helpdesk().unwrap();
        assert_eq!(hd.daily_message_cap, 20);
        assert_eq!(hd.retention.conversations.as_hours(), 60 * 24);
        assert_eq!(hd.retention.tool_steps.as_hours(), 14 * 24);
        assert_eq!(hd.retention.verified_links.as_hours(), 365 * 24);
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
        assert!(matches!(err, ConfigError::Invalid(_)));
        insta::assert_snapshot!(
            err.to_string().replace(path.to_str().unwrap(), "[COMPANY]"),
            @r"
        refused; nothing was written:
        [COMPANY]: connectors.slack.handle: missing; the channel handle people address for this connector (for example `@office`)
        "
        );

        let migrate_err = crate::config::migrate(&home, &Layer::company(company)).unwrap_err();
        assert!(matches!(migrate_err, ConfigError::Invalid(_)));
        insta::assert_snapshot!(
            migrate_err.to_string().replace(path.to_str().unwrap(), "[COMPANY]"),
            @r"
        refused; nothing was written:
        [COMPANY]: connectors.slack.handle: missing; the channel handle people address for this connector (for example `@office`)
        "
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), golden_v7);
    }

    #[test]
    fn golden_v17_global_screening_mapping_migrates_to_v18_ordered_list()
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
        let expected_current = "\
schema_version: 19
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
      api_key: '${SCREENING_TOKEN}'
      timeout: 30
  transcription:
    url: http://127.0.0.1:8000/v1
    model: whisper-local
    timeout: 90
";
        crate::fsx::atomic_write(&home.global_config(), golden_v17.as_bytes())?;

        let view = crate::config::inspect_layer(&home, &Layer::Global)?;
        assert_eq!(view.schema_version, Some(17));
        assert_eq!(
            view.value.as_ref(),
            Some(&yaml(expected_current)),
            "in-memory diagnostic conversion must wrap llm.screening into a one-entry list without resolving secrets"
        );
        assert_eq!(std::fs::read_to_string(home.global_config())?, golden_v17);

        let pending = crate::config::machine_migration(&home)?;
        assert_eq!(pending.documents().len(), 1);
        assert_eq!(pending.documents()[0].from, 17);
        assert_eq!(pending.documents()[0].to, GLOBAL_SCHEMA_VERSION);

        let upcycled = upcycle(yaml(golden_v17), LayerKind::Global, None);
        assert_eq!(upcycled, yaml(expected_current));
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

        let write_home = home.opened(crate::home::Opening::Boundary);
        let mut applied = Vec::new();
        pending.apply(&write_home, |doc| applied.push((doc.from, doc.to)))?;
        assert_eq!(applied, vec![(17, GLOBAL_SCHEMA_VERSION)]);
        let persisted = std::fs::read_to_string(write_home.global_config())?;
        assert!(!persisted.contains("sk-golden-secret-synth"));
        assert_eq!(yaml(&persisted), yaml(expected_current));
        assert!(
            crate::config::machine_migration(&write_home)?
                .documents()
                .is_empty()
        );
        let read_home = home.opened(crate::home::Opening::Read);
        assert!(matches!(
            crate::config::inspect_global_screening(&read_home)?,
            crate::config::LlmAdmission::Admitted(_)
        ));
        Ok(())
    }

    #[test]
    fn golden_v18_global_retires_tunnel_image_and_preserves_other_settings()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new())?;
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf())
            .opened(crate::home::Opening::Diagnostic);
        crate::config::set_secret(&home, "CF_TUNNEL_TOKEN", "golden-tunnel-token-synth")?;

        let golden_v18 = "\
schema_version: 18
ingress:
  computer: 0123456789abcdef0123456789abcdef
  port: 8787
  url: https://in-acme.example.com
  tunnel:
    token: '${CF_TUNNEL_TOKEN}'
    image: cloudflare/cloudflared:2026.12.2
    metrics_port: 20249
";
        let expected_v19 = "\
schema_version: 19
ingress:
  computer: 0123456789abcdef0123456789abcdef
  port: 8787
  url: https://in-acme.example.com
  tunnel:
    token: '${CF_TUNNEL_TOKEN}'
    metrics_port: 20249
";
        crate::fsx::atomic_write(&home.global_config(), golden_v18.as_bytes())?;

        let view = crate::config::inspect_layer(&home, &Layer::Global)?;
        assert_eq!(view.schema_version, Some(18));
        assert_eq!(view.value.as_ref(), Some(&yaml(expected_v19)));
        assert_eq!(std::fs::read_to_string(home.global_config())?, golden_v18);

        let upcycled = upcycle(yaml(golden_v18), LayerKind::Global, None);
        assert_eq!(upcycled, yaml(expected_v19));
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Global).is_empty());

        let write_home = home.opened(crate::home::Opening::Boundary);
        let pending = crate::config::machine_migration(&home)?;
        let mut applied = Vec::new();
        pending.apply(&write_home, |doc| applied.push((doc.from, doc.to)))?;
        assert_eq!(applied, vec![(18, GLOBAL_SCHEMA_VERSION)]);
        let persisted = std::fs::read_to_string(write_home.global_config())?;
        assert!(!persisted.contains("golden-tunnel-token-synth"));
        assert_eq!(yaml(&persisted), yaml(expected_v19));

        let read_home = home.opened(crate::home::Opening::Read);
        let crate::config::TunnelAdmission::Admitted(cfg) =
            crate::config::inspect_global_tunnel(&read_home)?
        else {
            panic!("migrated tunnel declaration must admit cleanly");
        };
        assert_eq!(cfg.metrics_port, 20249);
        assert_eq!(cfg.token.expose(), "golden-tunnel-token-synth");
        Ok(())
    }

    #[test]
    fn golden_v9_company_migrates_to_v10_preserving_email_and_settings() {
        let v9 = "\
schema_version: 9
company: acme
email:
  host: smtp.acme.test
  port: 587
  tls: starttls
  username: mailer@acme.test
  password: '${SMTP_PASS}'
  from: 'Acme <no-reply@acme.test>'
";
        let upcycled = upcycle(yaml(v9), LayerKind::Company, None);
        assert_eq!(
            upcycled["schema_version"].as_u64(),
            Some(COMPANY_SCHEMA_VERSION)
        );
        assert_eq!(upcycled["email"]["host"].as_str(), Some("smtp.acme.test"));
        assert!(crate::config::_schema::check(&upcycled, LayerKind::Company).is_empty());
    }
}
