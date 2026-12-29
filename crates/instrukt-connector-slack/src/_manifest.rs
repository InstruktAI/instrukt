//! The manifest the company's Slack app is created from (`slack-connector`
//! spec, The Slack app), and the bot scopes it requests.

/// The manifest the company's Slack app is created from, in full; its bot
/// scopes are the inventory checked at admission (all withhold serving except
/// [`NON_WITHHOLDING_SCOPES`]).
pub(crate) const MANIFEST: &str = include_str!("app-manifest.yaml");

/// Manifest bot scopes whose absence does not withhold serving: the connector
/// serves while surfacing a standing finding until the app is reinstalled.
pub(crate) const NON_WITHHOLDING_SCOPES: [&str; 4] = [
    "files:read",
    "reactions:write",
    "channels:join",
    "channels:manage",
];

/// Manifest bot scopes a connector needs only where the company turned
/// customer channels on; elsewhere their absence is no finding.
const CUSTOMER_CHANNEL_SCOPES: [&str; 2] = ["channels:join", "channels:manage"];

/// How a missing scope is granted, as a finding or a failed call says it.
pub(crate) const GRANT_SCOPES: &str = "a person who may manage the workspace's Slack apps reinstalls the app with the scopes `instrukt config schema --company <name> connectors.slack` shows";

/// The bot scopes a connector is checked for: those of the manifest, without
/// [`CUSTOMER_CHANNEL_SCOPES`] where customer channels are off. Scopes outside
/// [`NON_WITHHOLDING_SCOPES`] withhold serving when absent, while missing
/// non-withholding scopes admit the connector with a standing finding
/// (`slack-connector` spec, Connection).
pub(crate) fn required_bot_scopes(
    customer_channels: bool,
) -> Result<Vec<String>, serde_yaml_ng::Error> {
    let mut scopes = manifest_bot_scopes()?;
    scopes.retain(|scope| customer_channels || !CUSTOMER_CHANNEL_SCOPES.contains(&scope.as_str()));
    Ok(scopes)
}

fn manifest_bot_scopes() -> Result<Vec<String>, serde_yaml_ng::Error> {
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
    use super::{CUSTOMER_CHANNEL_SCOPES, required_bot_scopes};

    #[test]
    fn the_customer_channel_scopes_are_asked_for_only_where_the_company_uses_them() {
        let off = required_bot_scopes(false).unwrap();
        let on = required_bot_scopes(true).unwrap();
        assert!(!off.is_empty());
        let added: Vec<&str> = on
            .iter()
            .map(String::as_str)
            .filter(|scope| !off.iter().any(|kept| kept == scope))
            .collect();
        assert_eq!(added, CUSTOMER_CHANNEL_SCOPES);
    }
}
