//! Persisted operator restrictions and the ordered selection they govern.

#[path = "support/runtime_declaration.rs"]
mod runtime_declaration;

use instrukt_core::config::{AgentSelection, Configuration, install_runtime_declarations};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::ProfileName;
use instrukt_runner::agents::{Availability, AvailabilityStatus, mark_availability, select};
use instrukt_runtime::{ProviderFacts, ProviderSnapshot, ReportedModel};

fn check_first_eligible(model: Option<&str>, expired: bool, expected: usize) -> anyhow::Result<()> {
    install_runtime_declarations(&runtime_declaration::RUNTIMES);
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    fsx::write(
        home.agents_file(),
        r#"schema_version: 5
default:
  candidates:
    - {profile: claude, model: claude-sonnet-5-5, effort: high}
    - {profile: claude, model: claude-sonnet-5-5, effort: low}
    - {profile: codex, model: different}
    - {profile: claude, model: claude-opus-5-5}
"#,
    )?;
    let now = "2030-01-01T00:00:00Z".parse()?;
    let expiry = "2030-01-02T00:00:00Z".parse()?;
    mark_availability(
        &home,
        &Availability {
            profile: ProfileName::parse("claude")?,
            model: model.map(str::to_owned),
            status: AvailabilityStatus::Unavailable,
            until: model.map(|_| expiry),
            reason: Some("capacity".into()),
        },
        now,
    )?;
    let config = Configuration::load(&home, None)?;
    let candidates = config.agents()?.select(None, None)?;
    let selected = select(&home, &candidates, None, if expired { expiry } else { now })?;
    assert_eq!(selected, candidates[expected]);
    Ok(())
}

#[test]
fn restricted_model_skips_other_efforts_and_respects_interleaving() -> anyhow::Result<()> {
    check_first_eligible(Some("claude-sonnet-5-5"), false, 2)
}

#[test]
fn restricted_profile_falls_through_to_the_next_profile() -> anyhow::Result<()> {
    check_first_eligible(None, false, 2)
}

#[test]
fn model_restriction_expires_at_equality() -> anyhow::Result<()> {
    check_first_eligible(Some("claude-sonnet-5-5"), true, 0)
}

/// The first of `claude`'s model and `codex`'s that a runtime admits when it
/// says `unavailable` and `models` of the first one's provider.
fn chosen(
    first_model: &str,
    unavailable: Option<&str>,
    models: &[&str],
) -> anyhow::Result<AgentSelection> {
    install_runtime_declarations(&runtime_declaration::RUNTIMES);
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    fsx::write(
        home.agents_file(),
        format!(
            "schema_version: 5\ndefault:\n  candidates:\n    - {{profile: claude, model: {first_model}}}\n    - {{profile: codex, model: second}}\n"
        ),
    )?;
    let candidates = Configuration::load(&home, None)?
        .agents()?
        .select(None, None)?;
    let provider = |of: usize, unavailable: Option<&str>, models: &[&str]| ProviderFacts {
        instance: candidates[of].instance.clone(),
        kind: Some(candidates[of].kind),
        unavailable_reason: unavailable.map(str::to_owned),
        models: models
            .iter()
            .map(|name| ReportedModel {
                name: (*name).to_owned(),
                aliases: Vec::new(),
            })
            .collect(),
        usage: Vec::new(),
    };
    let reported = ProviderSnapshot {
        providers: vec![
            provider(0, unavailable, models),
            provider(1, None, &["second"]),
        ],
        native_picks: vec!["auto".into()],
    };
    let now = "2030-01-01T00:00:00Z".parse()?;
    Ok(select(&home, &candidates, Some(&reported), now)?)
}

#[test]
fn a_provider_the_runtime_reports_unusable_is_skipped() -> anyhow::Result<()> {
    assert_eq!(
        chosen("first", Some("not installed"), &["first"])?.model,
        "second"
    );
    Ok(())
}

#[test]
fn a_model_the_runtime_does_not_report_is_skipped() -> anyhow::Result<()> {
    assert_eq!(chosen("first", None, &["another"])?.model, "second");
    Ok(())
}

#[test]
fn a_choice_left_to_the_runtime_needs_no_reported_model() -> anyhow::Result<()> {
    assert_eq!(chosen("auto", None, &[])?.model, "auto");
    Ok(())
}
