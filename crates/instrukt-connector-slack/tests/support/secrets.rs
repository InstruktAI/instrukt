//! Shared `SecretResolver` double for `instrukt-connector-slack` integration tests.

use instrukt_connector::{ConnectorError, SecretResolver};

pub struct StaticSecrets;

impl SecretResolver for StaticSecrets {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        match reference {
            "${APP}" => Ok("xapp-test".into()),
            "${BOT}" => Ok("xoxb-test".into()),
            _ => Err(ConnectorError::new("unknown secret")),
        }
    }
}
