//! Persisted operator restrictions and the ordered selection they govern.

use instrukt_core::config::{
    AgentPreference, Configuration, NativeCapabilities, RuntimeDeclaration, SHIPPED_AGENTS, Tier,
    install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::ProfileName;
use instrukt_runner::agents::{Availability, AvailabilityStatus, mark_availability, selections};

// Selection reads configuration, not a live runtime. Give the configuration
// registry the declaration it requires without installing a runtime adapter.
static RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
    name: "t3",
    purges_threads: true,
    worktree_create: true,
    worktree_attach: true,
    cold_text_source: true,
    link: false,
    notify: false,
    unattended_agent_selection: true,
    native_capabilities: NativeCapabilities {
        shared_delegation: true,
        worktree_attach: true,
        agent_selection: true,
    },
    shipped_yaml: "",
    legacy_history_normalizer: None,
};
static RUNTIMES: [&RuntimeDeclaration; 1] = [&RUNTIME];

fn check_first_eligible(
    model: Option<&str>,
    expired: bool,
    profile_index: usize,
    model_index: usize,
) -> anyhow::Result<()> {
    install_runtime_declarations(&RUNTIMES);
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    let mut agents: serde_yaml_ng::Value = serde_yaml_ng::from_str(SHIPPED_AGENTS)?;
    agents["profiles"]["claude"]["strong"] = serde_yaml_ng::from_str(
        "[{model: claude-sonnet-5-5, effort: high}, {model: claude-opus-5-5, effort: high}]",
    )?;
    fsx::write(home.agents_file(), serde_yaml_ng::to_string(&agents)?)?;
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
    let order = [
        AgentPreference {
            agent: ProfileName::parse("claude")?,
            tier: Some(Tier::Strong),
        },
        AgentPreference {
            agent: ProfileName::parse("codex")?,
            tier: Some(Tier::Strong),
        },
    ];
    let selected = selections(&config, &home, &order, if expired { expiry } else { now })?;
    let expected_profile = &order[profile_index].agent;
    let expected_model =
        agents["profiles"][expected_profile.as_str()]["strong"][model_index]["model"]
            .as_str()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "missing model {model_index} for fixture profile {expected_profile}"
                )
            })?;
    assert_eq!(&selected[0].profile, expected_profile);
    assert_eq!(selected[0].model, expected_model);
    Ok(())
}

#[test]
fn restricted_model_falls_through_its_own_profiles_chain_first() -> anyhow::Result<()> {
    check_first_eligible(Some("claude-sonnet-5-5"), false, 0, 1)
}

#[test]
fn restricted_profile_falls_through_to_the_next_profile() -> anyhow::Result<()> {
    check_first_eligible(None, false, 1, 0)
}

#[test]
fn model_restriction_expires_at_equality() -> anyhow::Result<()> {
    check_first_eligible(Some("claude-sonnet-5-5"), true, 0, 0)
}
