//! The messaging endpoints' settings (`nats`, global only): its declaration
//! demands the local NATS server, installation writes that server's address
//! and this computer's key reference, and an optional cluster address names
//! the server several computers share
//! (`project/instrukt/spec/feature/runner/module-installation`, Local NATS
//! server). The key's seed is resolved only for a connection.

use serde_yaml_ng::Value;

use super::_error::ConfigError;
use super::Configuration;

/// The top-level global-layer key declaring the local NATS server.
pub const NATS_KEY: &str = "nats";

/// The scheme and host of every local NATS client address: the server
/// listens on the loopback address only.
pub const NATS_LOOPBACK_PREFIX: &str = "nats://127.0.0.1:";

/// The client listener's port in a local NATS address, when it is one.
pub fn nats_loopback_port(url: &str) -> Option<u16> {
    url.strip_prefix(NATS_LOOPBACK_PREFIX)?
        .parse()
        .ok()
        .filter(|port| *port != 0)
}

/// Whether `url` is a NATS address with a host and a port: what a cluster
/// endpoint is named by.
pub fn is_nats_address(url: &str) -> bool {
    url.strip_prefix("nats://")
        .and_then(|address| address.rsplit_once(':'))
        .is_some_and(|(host, port)| {
            !host.is_empty()
                && !host.contains(['/', '@', ':'])
                && port.parse::<u16>().is_ok_and(|port| port != 0)
        })
}

/// What the global layer declares under `nats`, unresolved: a key left out
/// is one installation has not written yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NatsDeclaration {
    /// The local server's address, `nats.local.url`.
    pub local_url: Option<String>,
    /// `nats.local.owned`: installation wrote that address for a server it
    /// places; an address without it names an operator's server.
    pub local_owned: bool,
    /// The `${NAME}` reference to this computer's key seed in `secrets.env`.
    pub seed: Option<String>,
    /// The cluster endpoint's address, `nats.cluster.url`.
    pub cluster_url: Option<String>,
}

/// The settings a client connects with, the seed resolved. Debug output
/// leaves the seed out.
#[derive(Clone)]
pub struct NatsSettings {
    /// The local endpoint: this computer's server.
    pub local: String,
    /// The cluster endpoint, `None` when only the local one is configured.
    pub cluster: Option<String>,
    /// This computer's key seed, presented to both endpoints.
    pub seed: String,
}

impl std::fmt::Debug for NatsSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NatsSettings")
            .field("local", &self.local)
            .field("cluster", &self.cluster)
            .finish_non_exhaustive()
    }
}

impl Configuration {
    /// The `nats` declaration, `None` when the global layer declares none.
    pub fn nats_declaration(&self) -> Result<Option<NatsDeclaration>, ConfigError> {
        let Some(raw) = self.nats_raw() else {
            return Ok(None);
        };
        if raw.is_null() {
            return Ok(Some(NatsDeclaration::default()));
        }
        if !raw.is_mapping() {
            return Err(invalid("", "expected a mapping"));
        }
        let text = |value: Option<&Value>, key: &str| -> Result<Option<String>, ConfigError> {
            match value {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(text)) => Ok(Some(text.clone())),
                Some(_) => Err(invalid(key, "expected a string")),
            }
        };
        let url = |scope: &str| -> Result<Option<String>, ConfigError> {
            match raw.get(scope) {
                None | Some(Value::Null) => Ok(None),
                Some(endpoint) if endpoint.is_mapping() => {
                    text(endpoint.get("url"), &format!("{scope}.url"))
                }
                Some(_) => Err(invalid(scope, "expected a mapping")),
            }
        };
        let owned = match raw.get("local").and_then(|local| local.get("owned")) {
            None | Some(Value::Null) => false,
            Some(Value::Bool(owned)) => *owned,
            Some(_) => return Err(invalid("local.owned", "expected a boolean")),
        };
        Ok(Some(NatsDeclaration {
            local_url: url("local")?,
            local_owned: owned,
            seed: text(raw.get("seed"), "seed")?,
            cluster_url: url("cluster")?,
        }))
    }

    /// The settings a client connects to the messaging endpoints with, the
    /// seed resolved from `secrets.env`; refused while installation has not
    /// written them.
    pub fn nats(&self) -> Result<NatsSettings, ConfigError> {
        let declared = self
            .nats_declaration()?
            .ok_or_else(|| invalid("", "not declared; declare `nats` in the global layer"))?;
        let unwritten = |key: &str| invalid(key, "not written yet; run `instrukt install`");
        let local = declared.local_url.ok_or_else(|| unwritten("local.url"))?;
        if nats_loopback_port(&local).is_none() {
            return Err(invalid("local.url", "expected nats://127.0.0.1:<port>"));
        }
        if declared
            .cluster_url
            .as_deref()
            .is_some_and(|url| !is_nats_address(url))
        {
            return Err(invalid("cluster.url", "expected nats://<host>:<port>"));
        }
        let seed = self.secret(&declared.seed.ok_or_else(|| unwritten("seed"))?)?;
        Ok(NatsSettings {
            local,
            cluster: declared.cluster_url,
            seed,
        })
    }
}

fn invalid(field: &str, message: &str) -> ConfigError {
    ConfigError::InvalidValue {
        key: if field.is_empty() {
            NATS_KEY.into()
        } else {
            format!("{NATS_KEY}.{field}")
        },
        message: message.into(),
    }
}

/// Replaces the seed reference in a read, as the transport's credentials are.
pub(super) fn redact(value: &mut Value) {
    if let Some(seed) = value
        .get_mut(NATS_KEY)
        .and_then(|nats| nats.get_mut("seed"))
    {
        *seed = Value::String("[redacted]".into());
    }
}
