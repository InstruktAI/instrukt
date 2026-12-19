//! Shared `SecretResolver` double for `instrukt-connector-teams` integration tests.

use std::collections::HashMap;

use instrukt_connector::{ConnectorError, SecretResolver};

pub struct MapSecrets(pub HashMap<String, String>);

impl MapSecrets {
    pub fn from_pairs<const N: usize>(pairs: [(&str, &str); N]) -> Self {
        Self(
            pairs
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        )
    }
}

impl SecretResolver for MapSecrets {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        self.0
            .get(reference)
            .cloned()
            .ok_or_else(|| ConnectorError::new(format!("unknown secret {reference}")))
    }
}
