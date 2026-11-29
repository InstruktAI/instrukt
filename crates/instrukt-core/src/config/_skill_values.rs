//! Release-authored lookup for standalone documentation, with no local inputs.

use serde_yaml_ng::Value;

use super::_interpolate::at_path;
use super::ConfigError;

const SOURCE: &str = include_str!("shipped/skills.yaml");
const SOURCE_PATH: &str = "config/shipped/skills.yaml";

/// Immutable generic values shipped with the rendering release.
#[derive(Debug, Clone)]
pub struct SkillValues {
    value: Value,
}

impl SkillValues {
    /// Load release data without configuration, environment or runtime selection.
    pub fn shipped() -> Result<Self, ConfigError> {
        let value = serde_yaml_ng::from_str(SOURCE).map_err(|source| ConfigError::Parse {
            path: SOURCE_PATH.into(),
            source,
        })?;
        Ok(Self { value })
    }

    /// Read an explicit generic key, refusing anything absent from the release.
    pub fn get(&self, path: &str) -> Result<Value, ConfigError> {
        let (_, value) = at_path(&self.value, &path.split('.').collect::<Vec<_>>(), path)?;
        Ok(value.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::SkillValues;
    use crate::config::{_runtime::ACTIONS, ConfigError};

    #[test]
    fn generic_actions_resolve_without_a_selected_runtime() {
        let values = SkillValues::shipped().unwrap();
        for (action, _) in ACTIONS {
            assert!(
                !values
                    .get(&format!("runtime.{action}"))
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(matches!(
            values.get("runtime.session_id"),
            Err(ConfigError::MissingKey { .. })
        ));
    }

    #[test]
    fn an_absent_generic_key_is_refused() {
        assert!(matches!(
            SkillValues::shipped().unwrap().get("unknown.key"),
            Err(ConfigError::MissingKey { .. })
        ));
    }
}
