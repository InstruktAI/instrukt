//! The manifest the company's Slack app is created from (`slack-connector`
//! spec, The Slack app), and the bot scopes it requests.

/// The manifest the company's Slack app is created from, in full; its bot
/// scopes are the inventory checked at admission (all withhold serving except
/// [`NON_WITHHOLDING_SCOPES`]).
pub(crate) const MANIFEST: &str = include_str!("app-manifest.yaml");

/// Manifest bot scopes whose absence does not withhold serving: the connector
/// serves while surfacing a standing finding until the app is reinstalled.
pub(crate) const NON_WITHHOLDING_SCOPES: [&str; 2] = ["files:read", "reactions:write"];

/// How a missing scope is granted, as a finding or a failed call says it.
pub(crate) const GRANT_SCOPES: &str = "a person who may manage the workspace's Slack apps reinstalls the app with the scopes `instrukt config schema --company <name> connectors.slack` shows";

/// The bot scopes the app's manifest requests: scopes outside
/// [`NON_WITHHOLDING_SCOPES`] withhold serving when absent, while missing
/// non-withholding scopes admit the connector with a standing finding
/// (`slack-connector` spec, Connection).
pub(crate) fn manifest_bot_scopes() -> Result<Vec<String>, serde_yaml_ng::Error> {
    #[derive(serde::Deserialize)]
    struct Manifest {
        oauth_config: OauthConfig,
    }
    #[derive(serde::Deserialize)]
    struct OauthConfig {
        scopes: Scopes,
    }
    #[derive(serde::Deserialize)]
    struct Scopes {
        bot: Vec<String>,
    }
    serde_yaml_ng::from_str::<Manifest>(MANIFEST).map(|manifest| manifest.oauth_config.scopes.bot)
}

#[cfg(test)]
mod tests {
    use super::manifest_bot_scopes;

    #[test]
    fn the_shipped_manifest_names_the_requested_bot_scopes() {
        assert!(!manifest_bot_scopes().unwrap().is_empty());
    }
}
