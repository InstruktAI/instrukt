//! Isolated-home admission and secret-resolution integration checks for global
//! `llm.transcription` configuration.

use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use instrukt_core::config::{
    Admitted, CONFIG_FILE_NAME, DEFAULT_TRANSCRIPTION_TIMEOUT_SECS, GLOBAL_SCHEMA_VERSION,
    LlmAdmission, PROJECT_SCHEMA_VERSION, inspect_global_transcription,
};
use instrukt_core::fsx;
use instrukt_core::home::{Home, Opening};
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::publication::PublishedRecord;

#[test]
fn admitted_load_isolates_invalid_transcription_from_screening_and_todos()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().join("home")).opened(Opening::Diagnostic);
    let checkout = dir.path().join("proj");
    fsx::create_dir_all(home.root())?;
    fsx::create_dir_all(&checkout)?;
    fsx::write(
        home.global_config(),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nllm:\n  screening:\n    - url: http://127.0.0.1:1234/v1\n      model: plain\n  transcription:\n    url: http://remote.example.com/v1\n    model: whisper\n",
        ),
    )?;
    fsx::write(
        checkout.join(CONFIG_FILE_NAME),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: proj\ngithub: {{repository: acme/proj}}\n",
        ),
    )?;
    instrukt_core::git::run(&checkout, ["init", "--quiet", "--initial-branch=main"])?;
    instrukt_core::git::run(&checkout, ["config", "user.email", "test@example.com"])?;
    instrukt_core::git::run(&checkout, ["config", "user.name", "Test"])?;
    instrukt_core::git::run(&checkout, ["add", CONFIG_FILE_NAME])?;
    instrukt_core::git::run(&checkout, ["commit", "--quiet", "-m", "init proj"])?;
    fsx::create_dir_all(home.publication_state_dir())?;
    let record = PublishedRecord {
        project: ProjectSlug::parse("proj")?,
        checkout,
        commit: CommitSha::parse("0123456789abcdef0123456789abcdef01234567")?,
        remote: None,
    };
    fsx::write(
        home.publication_state_dir().join("proj.yaml"),
        serde_yaml_ng::to_string(&record)?,
    )?;

    let candidate = Admitted::load(&home)?;
    assert!(candidate.complete);
    assert!(candidate.generation.llm_transcription_withheld());
    assert!(!candidate.generation.llm_screening_withheld());
    assert!(!candidate.generation.todos_withheld());
    assert!(matches!(
        candidate.generation.llm_transcription(),
        LlmAdmission::Withheld(_)
    ));
    assert!(
        candidate.generation.projects()[0].todos,
        "invalid llm.transcription must not withhold modules.todos"
    );
    Ok(())
}

#[test]
fn admitted_load_isolates_invalid_screening_from_valid_transcription()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Diagnostic);
    fsx::create_dir_all(home.root())?;
    fsx::write(
        home.global_config(),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nllm:\n  screening:\n    - url: http://remote.example.com/v1\n      model: plain\n  transcription:\n    url: http://127.0.0.1:8000/v1\n    model: whisper-1\n",
        ),
    )?;

    let candidate = Admitted::load(&home)?;
    assert!(candidate.complete);
    assert!(candidate.generation.llm_screening_withheld());
    assert!(!candidate.generation.llm_transcription_withheld());
    assert!(matches!(
        candidate.generation.llm_transcription(),
        LlmAdmission::Admitted(cfg) if cfg.model == "whisper-1"
    ));
    Ok(())
}

#[test]
fn admitted_load_non_mapping_llm_withholds_both_purposes_while_admitting_global_layer()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Diagnostic);
    fsx::create_dir_all(home.root())?;
    fsx::write(
        home.global_config(),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nllm: not-a-mapping\n"),
    )?;

    let candidate = Admitted::load(&home)?;
    assert!(candidate.complete);
    assert!(candidate.generation.llm_screening_withheld());
    assert!(candidate.generation.llm_transcription_withheld());
    assert!(matches!(
        candidate.generation.llm_transcription(),
        LlmAdmission::Withheld(_)
    ));
    Ok(())
}

#[test]
fn inspect_global_transcription_defaults_timeout_and_resolves_secret()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    let secrets = home.secrets_file();
    fsx::write(&secrets, "STT_KEY=stt-token-42\n")?;
    fsx::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600))?;
    fsx::write(
        home.global_config(),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nllm:\n  transcription:\n    url: http://127.0.0.1:8000/v1\n    model: whisper-1\n    api_key: '${{STT_KEY}}'\n",
        ),
    )?;
    let LlmAdmission::Admitted(cfg) = inspect_global_transcription(&home)? else {
        return Err("expected admitted transcription endpoint".into());
    };
    assert_eq!(cfg.model, "whisper-1");
    assert_eq!(
        cfg.timeout,
        Duration::from_secs(DEFAULT_TRANSCRIPTION_TIMEOUT_SECS)
    );
    assert_eq!(
        cfg.api_key.as_ref().map(|s| s.expose()),
        Some("stt-token-42")
    );
    Ok(())
}
