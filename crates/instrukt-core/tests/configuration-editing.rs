//! Configuration patching through its file-backed public interface.

use std::{fs, io::Read, sync::Barrier, thread};

use instrukt_core::config::{
    Agents, CONFIG_FILE_NAME, ConfigError, Effort, GLOBAL_SCHEMA_VERSION, Layer,
    PROJECT_SCHEMA_VERSION, agents_revision, machine_migration, parse_patch, patch, patch_agents,
    revision,
};
use instrukt_core::{
    capabilities::RoleClass,
    fsx,
    home::{Home, Opening},
    ids::{ProfileName, RoleName},
};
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
    schema_version: 18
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

#[test]
fn upgrading_a_custom_coordinator_preserves_the_independent_standing_role() -> Result<()> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    let control = Agents::load(&home)?;
    // Distinct fixture models expose which chain each role took without
    // pinning a release's model catalogue.
    let old = r#"schema_version: 4
roles: {coordinator: {tier: light}}
profiles:
  claude:
    instance: account-a
    light: [{model: small-a, effort: low}]
    strong: [{model: custom-a, effort: medium, fastMode: true}]
  antigravity:
    instance: account-b
    light: [{model: small-b, effort: high}]
    strong: [{model: large-b, effort: high}]
  codex:
    instance: account-c
    light: [{model: small-c, effort: low}]
"#;
    fsx::write(home.agents_file(), old)?;
    let pending = machine_migration(&home)?;
    assert!(!pending.is_empty());
    let preview = Agents::load(&home.opened(Opening::Diagnostic))?;
    assert_eq!(fs::read(home.agents_file())?, old.as_bytes());
    pending.apply(&home, |_| {})?;
    let loaded = Agents::load(&home)?;
    let custom = RoleName::parse("coordinator")?;
    let standing = RoleName::parse("sdlc-coordinator")?;
    let profiles = &serde_yaml_ng::from_str::<serde_json::Value>(old)?["profiles"];
    let check_choices = |role: &RoleName, tier: &str, order: &[&str]| -> Result<()> {
        let picks = loaded.select(Some(role.as_str()), None)?;
        assert_eq!(preview.select(Some(role.as_str()), None)?, picks);
        assert_eq!(picks.len(), order.len());
        for (pick, &account) in picks.iter().zip(order) {
            let profile = &profiles[account];
            let choice = &profile[tier][0];
            assert_eq!(pick.profile, ProfileName::parse(account)?);
            assert_eq!(profile["instance"], pick.instance.as_str());
            assert_eq!(choice["model"], pick.model);
            assert_eq!(choice["effort"], serde_json::to_value(pick.effort)?);
            assert_eq!(choice.get("fastMode"), pick.options.get("fastMode"));
        }
        Ok(())
    };
    check_choices(&custom, "light", &["claude", "antigravity", "codex"])?;
    check_choices(&standing, "strong", &["antigravity", "claude"])?;

    let check_permissions = |agents: &Agents| -> Result<()> {
        let defaults = control.capabilities("default")?;
        let ordinary = agents.capabilities(custom.as_str())?;
        assert_eq!(RoleName::parse(&ordinary.role)?, custom);
        assert_eq!(ordinary.class, defaults.class);
        assert_eq!(ordinary.grants, defaults.grants);
        assert!(agents.roles[custom.as_str()].github_app.is_none());
        let project = agents.capabilities(standing.as_str())?;
        assert_eq!(RoleName::parse(&project.role)?, standing);
        assert_eq!(project.class, RoleClass::Standing);
        assert_eq!(
            project.grants,
            control.capabilities(standing.as_str())?.grants
        );
        assert_eq!(
            agents.roles[standing.as_str()].github_app,
            control.roles[standing.as_str()].github_app
        );
        Ok(())
    };
    check_permissions(&preview)?;
    check_permissions(&loaded)?;
    let update =
        parse_patch("roles: {coordinator: {candidates: [{profile: codex, model: edited}]}}")?;
    patch_agents(&home, &agents_revision(&home)?, &update)?;
    let edited = Agents::load(&home)?;
    let changed = edited.select(Some(custom.as_str()), None)?;
    assert_eq!(changed.len(), 1);
    assert_eq!(
        update["roles"][custom.as_str()]["candidates"][0]["model"].as_str(),
        Some(changed[0].model.as_str())
    );
    assert_eq!(
        edited.select(Some(standing.as_str()), None)?,
        loaded.select(Some(standing.as_str()), None)?
    );
    check_permissions(&edited)?;
    assert!(machine_migration(&home)?.is_empty());
    Ok(())
}

#[test]
fn explicit_coordinator_keys_in_a_v4_source_conflict_before_reduction() -> Result<()> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    let old = "schema_version: 4\nroles: {coordinator: {}, sdlc-coordinator: {}}\n";
    fsx::write(home.agents_file(), old)?;
    let error = machine_migration(&home)
        .err()
        .ok_or("explicit v4 pair was accepted")?;
    let ConfigError::AgentsRoleConflict { retired, current } = error else {
        return Err(error.into());
    };
    let source: Value = serde_yaml_ng::from_str(old)?;
    let keys: Vec<_> = source["roles"]
        .as_mapping()
        .ok_or("missing fixture roles")?
        .keys()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(keys, [retired, current]);
    assert_eq!(fs::read(home.agents_file())?, old.as_bytes());
    Ok(())
}

#[test]
fn v4_todo_orchestrator_override_converts_onto_todo_owner_and_conflicts_if_both_named() -> Result<()>
{
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;

    // Explicit pair in v4 source conflicts before conversion.
    let pair = "schema_version: 4\nroles: {todo-orchestrator: {}, todo-owner: {}}\n";
    fsx::write(home.agents_file(), pair)?;
    let error = machine_migration(&home)
        .err()
        .ok_or("explicit v4 todo-orchestrator/todo-owner pair was accepted")?;
    assert!(
        matches!(
            error,
            ConfigError::AgentsRoleConflict {
                retired: "todo-orchestrator",
                current: "todo-owner",
            }
        ),
        "{error:?}"
    );

    // Custom v4 todo-orchestrator override converts onto todo-owner.
    let old =
        "schema_version: 4\nroles:\n  todo-orchestrator:\n    order: [codex]\n    tier: premium\n";
    fsx::write(home.agents_file(), old)?;
    let steps = machine_migration(&home)?;
    assert!(!steps.is_empty());
    steps.apply(&home, |_| {})?;
    let loaded = Agents::load(&home)?;
    assert!(!loaded.roles.contains_key("todo-orchestrator"));
    let owner = loaded.select(Some("todo-owner"), None)?;
    assert!(!owner.is_empty());
    assert_eq!(owner[0].profile.as_str(), "codex");
    Ok(())
}
