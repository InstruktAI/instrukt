//! The switchable modules: the one place their configuration keys are named.

/// A switchable module. Core has no switch; events follow `runner.runtime`
/// (or receive-only ingress) and blueprint follows `modules.todos`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Module {
    Todos,
    History,
}

impl Module {
    /// Every switchable module, in the order the schema lists them.
    pub const ALL: [Module; 2] = [Module::Todos, Module::History];

    /// The key below `modules` that switches it, and its name in `requires`.
    pub fn key(self) -> &'static str {
        match self {
            Module::Todos => "todos",
            Module::History => "history",
        }
    }

    /// The module a configuration key names.
    pub fn from_key(key: &str) -> Option<Module> {
        Module::ALL.into_iter().find(|module| module.key() == key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_module_round_trips_through_its_key() {
        for module in Module::ALL {
            assert_eq!(Module::from_key(module.key()), Some(module));
        }
        assert_eq!(Module::from_key("core"), None);
        assert_eq!(Module::from_key("events"), None);
        assert_eq!(Module::from_key("blueprint"), None);
    }
}
