//! Machine-wide release channel (`channel` in `~/.instrukt/instrukt.yaml`).
//!
//! Only `stable` and `edge` exist (defaulting to `stable`); there is no third
//! `nightly` channel (`project/instrukt/spec/feature/configuration/layered-configuration`).

use std::fmt;

use serde_yaml_ng::Value;

use super::_error::FindingKind;
use super::_schema::KeyFinding;

/// Top-level global-only key naming this computer's release channel.
pub const CHANNEL_KEY: &str = "channel";

/// The release channel this computer follows for automatic self-update and
/// fleet membership advertisement.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseChannel {
    /// Published SemVer releases (`0.x.*` patch auto-updates, `1.x` minor
    /// auto-updates, breaking releases held for `installation-inspector`).
    #[default]
    Stable,
    /// Rolling green `main` builds (published `<version>+edge.<sha12>` or
    /// host-verified `<version>+local.<sha40>`).
    Edge,
}

impl ReleaseChannel {
    /// All admitted channel values, in schema order.
    pub const ALL: [Self; 2] = [Self::Stable, Self::Edge];

    /// Canonical lowercase configuration/wire spelling (`"stable"` or `"edge"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Edge => "edge",
        }
    }

    /// Parse an exact canonical channel name (`"stable"` or `"edge"`).
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "stable" => Some(Self::Stable),
            "edge" => Some(Self::Edge),
            _ => None,
        }
    }
}

impl fmt::Display for ReleaseChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validate a `channel` value in the global layer.
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    if value.as_str().and_then(ReleaseChannel::parse).is_none() {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected `stable` or `edge`",
        ));
    }
}

/// JSON Schema of top-level global-only `channel`.
pub(super) fn json_schema() -> serde_json::Value {
    let mut schema = super::_schema::schema_for::<ReleaseChannel>();
    schema["default"] = serde_json::json!(ReleaseChannel::default().as_str());
    schema["description"] = serde_json::json!(
        "Machine release channel (`stable` or `edge`, default `stable`; no third `nightly` channel)."
    );
    schema
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        Configuration, FindingKind, GLOBAL_SCHEMA_VERSION, LayerKind, editor_schema,
        layer_json_schema,
    };
    use crate::home::Home;
    use serde_yaml_ng::Value;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn release_channel_parses_only_stable_and_edge_and_defaults_to_stable() {
        assert_eq!(ReleaseChannel::default(), ReleaseChannel::Stable);
        assert_eq!(
            ReleaseChannel::parse("stable"),
            Some(ReleaseChannel::Stable)
        );
        assert_eq!(ReleaseChannel::parse("edge"), Some(ReleaseChannel::Edge));
        assert_eq!(ReleaseChannel::parse("nightly"), None);
        assert_eq!(ReleaseChannel::parse("STABLE"), None);
        assert_eq!(ReleaseChannel::parse(""), None);
    }

    #[test]
    fn channel_validation_accepts_global_stable_and_edge_and_rejects_nightly_and_project_or_company()
     {
        let valid_global = yaml(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: edge\n"
        ));
        assert!(crate::config::_schema::check(&valid_global, LayerKind::Global).is_empty());

        let nightly = yaml(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: nightly\n"
        ));
        let findings = crate::config::_schema::check(&nightly, LayerKind::Global);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].key, CHANNEL_KEY);
        assert_eq!(findings[0].kind, FindingKind::InvalidValue);

        let non_string = yaml(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: true\n"
        ));
        let findings = crate::config::_schema::check(&non_string, LayerKind::Global);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].key, CHANNEL_KEY);
        assert_eq!(findings[0].kind, FindingKind::InvalidValue);

        let in_project = yaml(&format!(
            "schema_version: {}\nproject: demo\nchannel: edge\n",
            crate::config::PROJECT_SCHEMA_VERSION
        ));
        let findings = crate::config::_schema::check(&in_project, LayerKind::Project);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].key, CHANNEL_KEY);
        assert_eq!(findings[0].kind, FindingKind::NotPermittedInLayer);

        let in_company = yaml(&format!(
            "schema_version: {}\ncompany: acme\nchannel: stable\n",
            crate::config::COMPANY_SCHEMA_VERSION
        ));
        let findings = crate::config::_schema::check(&in_company, LayerKind::Company);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].key, CHANNEL_KEY);
        assert_eq!(findings[0].kind, FindingKind::NotPermittedInLayer);
    }

    #[test]
    fn json_schema_reflects_channel_only_in_global_layer() {
        let global = layer_json_schema(LayerKind::Global);
        let channel = &global["properties"]["channel"];
        assert_eq!(channel["type"], "string");
        assert_eq!(channel["enum"], serde_json::json!(["stable", "edge"]));
        assert_eq!(channel["default"], "stable");

        let project = layer_json_schema(LayerKind::Project);
        assert!(project["properties"].get("channel").is_none());
        let editor = editor_schema();
        assert!(editor["properties"].get("channel").is_none());
        let company = layer_json_schema(LayerKind::Company);
        assert!(company["properties"].get("channel").is_none());
    }

    #[test]
    fn effective_configuration_defaults_omitted_channel_to_stable_and_ignores_project_override() {
        crate::config::_runtime::install_fixture();
        let home = Home::at_user_home("/unused".into());

        let omitted = Configuration::from_layers(
            &home,
            Some(yaml(&format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"))),
            None,
        )
        .unwrap();
        assert_eq!(omitted.release_channel().unwrap(), ReleaseChannel::Stable);

        let edge_global = Configuration::from_layers(
            &home,
            Some(yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: edge\n"
            ))),
            Some((
                "/unused/project".into(),
                yaml(&format!(
                    "schema_version: {}\nproject: demo\nchannel: stable\n",
                    crate::config::PROJECT_SCHEMA_VERSION
                )),
            )),
        )
        .unwrap();
        assert_eq!(edge_global.release_channel().unwrap(), ReleaseChannel::Edge);
    }
}
