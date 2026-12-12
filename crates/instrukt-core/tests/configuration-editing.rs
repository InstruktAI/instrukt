//! Configuration patching through its file-backed public interface.

use std::{fs, io::Read, sync::Barrier, thread};

use instrukt_core::config::{
    Agents, CONFIG_FILE_NAME, ConfigError, Effort, GLOBAL_SCHEMA_VERSION, Layer,
    PROJECT_SCHEMA_VERSION, agents_revision, machine_migration, parse_patch, patch, patch_agents,
    revision,
};
use instrukt_core::{fsx, home::Home, ids::ProfileName};
use serde_yaml_ng::Value;
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[test]
fn concurrent_patches_from_one_revision_store_only_the_winner() -> Result<()> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let root = dir.path().join("repo");
    fsx::create_dir_all(&root)?;
    let path = root.join(CONFIG_FILE_NAME);
    let initial = format!(
        "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
    );
    fsx::write(&path, &initial)?;
    let layer = Layer::Project(root);
    let before = revision(&home, &layer)?;
    let gate = Barrier::new(2);
    let first = parse_patch("github: {approvers: [maintainer]}")?;
    let second = parse_patch("github: {repository: acme/demo}")?;
    let apply = |change: &Value| {
        gate.wait();
        patch(&home, &layer, &before, change)
    };
    let (a, b) = thread::scope(|scope| {
        let a = scope.spawn(|| apply(&first));
        let b = scope.spawn(|| apply(&second));
        (a.join(), b.join())
    });
    let (winner, new_revision, loser) = match (a, b) {
        (Ok(Ok(rev)), Ok(Err(err))) => (&first, rev, err),
        (Ok(Err(err)), Ok(Ok(rev))) => (&second, rev, err),
        other => panic!("expected exactly one successful writer: {other:?}"),
    };
    assert!(matches!(loser, ConfigError::RevisionMismatch { .. }));
    let mut expected: Value = serde_yaml_ng::from_str(&initial)?;
    expected["github"] = winner["github"].clone();
    assert_eq!(
        serde_yaml_ng::from_str::<Value>(&fs::read_to_string(path)?)?,
        expected
    );
    assert_eq!(revision(&home, &layer)?, new_revision);
    Ok(())
}

#[test]
fn global_patch_persists_yaml_11_boolean_words_as_strings() -> Result<()> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    let path = home.global_config();
    let initial = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n");
    fsx::write(&path, &initial)?;
    let mut old = fs::File::open(&path)?;
    let before = revision(&home, &Layer::Global)?;
    patch(
        &home,
        &Layer::Global,
        &before,
        &parse_patch("ticks: 'off'")?,
    )?;
    let mut previous = String::new();
    old.read_to_string(&mut previous)?;
    assert_eq!(previous, initial);
    let written = fs::read_to_string(path)?;
    insta::assert_snapshot!(written, @r"
    schema_version: 16
    ticks: 'off'
    ");
    Ok(())
}

#[test]
fn upgrading_partial_choices_keeps_company_accounts_separate_and_inheritance_live() -> Result<()> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let old = r#"schema_version: 4
default: {order: [claude, claude], tier: light}
roles:
  inherited: {github_app: author}
  named: {tier: premium}
  ordered: {order: [codex]}
profiles:
  codex: {light: [{model: custom, effort: medium}]}
  work:
    kind: codex
    instance: another
    light: [{model: light}]
    standard: [{model: ordinary}]
    strong: [{model: stronger}]
    premium: [{model: best, effort: low}, {model: best, effort: low}, {model: best, effort: high}]
"#;
    fsx::create_dir_all(home.root())?;
    fsx::write(home.agents_file(), old)?;
    let pending = machine_migration(&home)?;
    assert!(Agents::check_current(&home).is_err());
    assert_eq!(fs::read_to_string(home.agents_file())?, old);
    pending.apply(&home, |_| {})?;
    let agents = Agents::load(&home)?;
    let work = ProfileName::parse("work")?;
    let company = [work.clone(), ProfileName::parse("claude")?, work.clone()];
    let ordinary = agents.select(Some("named"), None)?;
    let routed = agents.select(Some("named"), Some(&company))?;
    assert_eq!(&routed[2..], ordinary);
    assert!(ordinary.iter().all(|c| c.profile != work));
    assert_eq!(routed[0].profile, work);
    assert_eq!(routed[1].profile, work);
    assert_eq!(routed[0].effort, Some(Effort::Low));
    assert_eq!(routed[1].effort, Some(Effort::High));
    let ordered = agents.select(Some("ordered"), None)?;
    assert_eq!(ordered.len(), 1);
    assert_eq!(ordered[0].effort, Some(Effort::Medium));
    let revision = agents_revision(&home)?;
    patch_agents(
        &home,
        &revision,
        &parse_patch("default: {candidates: [{profile: codex, model: changed}]}")?,
    )?;
    let edited = Agents::load(&home)?;
    assert_eq!(
        edited.select(Some("inherited"), None)?,
        edited.select(None, None)?
    );
    assert_eq!(edited.select(Some("named"), None)?, ordinary);
    assert!(edited.select(Some("inherited"), Some(&[work]))?.is_empty());
    assert!(machine_migration(&home)?.is_empty());
    Ok(())
}

#[test]
fn an_unused_invalid_chain_or_a_changed_source_never_gets_replaced() -> Result<()> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    fsx::write(home.agents_file(), "schema_version: 4\n")?;
    let pending = machine_migration(&home)?;
    let invalid = "schema_version: 4\nprofiles: {codex: {light: [{model: x, effort: bad}]}}";
    fsx::write(home.agents_file(), invalid)?;
    assert!(pending.apply(&home, |_| {}).is_err());
    assert!(machine_migration(&home).is_err());
    assert_eq!(fs::read_to_string(home.agents_file())?, invalid);
    Ok(())
}

#[test]
fn a_recognized_pending_copy_is_removed_only_on_upgrade() -> Result<()> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.state_dir())?;
    let old = "schema_version: 4\nroles: {planner: {tier: light}}";
    fsx::write(home.agents_file(), old)?;
    let deployment = serde_json::json!({"schema_version":1,"digest":"earlier","pending":hex::encode(Sha256::digest(old.as_bytes()))});
    fsx::write(home.agents_deployment_file(), deployment.to_string())?;
    let migration = machine_migration(&home)?;
    assert!(Agents::converge_file(&home).is_err());
    assert!(home.agents_file().exists() && home.agents_deployment_file().exists());
    migration.apply(&home, |_| {})?;
    assert!(!home.agents_file().exists() && !home.agents_deployment_file().exists());
    Ok(())
}
