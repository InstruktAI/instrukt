//! Configuration patching through its file-backed public interface.

use std::{fs, io::Read, sync::Barrier, thread};

use instrukt_core::config::{
    Agents, CONFIG_FILE_NAME, ConfigError, GLOBAL_SCHEMA_VERSION, Layer, PROJECT_SCHEMA_VERSION,
    machine_migration, parse_patch, patch, revision,
};
use instrukt_core::{fsx, home::Home};
use serde_yaml_ng::Value;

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
fn pre_v5_agents_file_is_refused_fail_closed() -> Result<()> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    let old = "schema_version: 4\nroles: {planner: {tier: light}}\n";
    fsx::write(home.agents_file(), old)?;
    assert!(matches!(
        Agents::check_current(&home),
        Err(ConfigError::UnsupportedSchema {
            found: 4,
            baseline: 5,
            ..
        })
    ));
    assert!(matches!(
        machine_migration(&home),
        Err(ConfigError::UnsupportedSchema {
            found: 4,
            baseline: 5,
            ..
        })
    ));
    assert_eq!(fs::read_to_string(home.agents_file())?, old);
    Ok(())
}
