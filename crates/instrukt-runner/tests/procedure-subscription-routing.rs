//! Subscription index failures exposed by the runner's operator read model.
#[path = "support/operator_status.rs"]
mod operator_status;

use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::index::GlobalIndex;
use instrukt_core::publication::PublishedRecord;
use operator_status::operator_status;

#[test]
fn missing_index_after_publication_is_not_an_empty_subscription_set() -> anyhow::Result<()> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let records = home.publication_state_dir();
    fsx::create_dir_all(&records)?;
    fsx::write(
        home.global_config(),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\n"),
    )?;
    let checkout = dir.path().join("demo");
    fsx::create_dir_all(&checkout)?;
    fsx::write(
        checkout.join("instrukt.yaml"),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
        ),
    )?;
    let record = PublishedRecord {
        project: ProjectSlug::parse("demo")?,
        commit: CommitSha::parse("0123456789012345678901234567890123456789")?,
        checkout,
        remote: None,
    };
    fsx::write(
        records.join("demo.yaml"),
        serde_yaml_ng::to_string(&record)?,
    )?;
    fsx::write(
        home.index_file(),
        serde_yaml_ng::to_string(&GlobalIndex::default())?,
    )?;

    let now = "2026-12-06T12:00:01Z".parse()?;
    let status = operator_status(&home, dir.path(), now)?;
    assert_eq!(
        status["consumers"]["subscriptions"],
        serde_json::json!({"dropped": []})
    );
    fsx::remove_file(home.index_file())?;
    let status = operator_status(&home, dir.path(), now)?;
    assert!(
        status["consumers"]["subscriptions"]["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty())
    );
    Ok(())
}
