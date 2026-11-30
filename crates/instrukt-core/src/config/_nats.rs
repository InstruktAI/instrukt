//! The local NATS server's settings (`nats`, global only): its declaration
//! demands the server, and installation writes its address, key reference and
//! domain (`project/instrukt/spec/feature/runner/module-installation`, Local
//! NATS server). The key's seed is resolved only for a connection.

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

/// What the global layer declares under `nats`, unresolved: a key left out
/// is one installation has not written yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NatsDeclaration {
    pub url: Option<String>,
    /// The `${NAME}` reference to the key's seed in `secrets.env`.
    pub seed: Option<String>,
    pub domain: Option<String>,
}

/// The settings a client connects with, the seed resolved. Debug output
/// leaves the seed out.
#[derive(Clone)]
pub struct NatsSettings {
    pub url: String,
    pub seed: String,
    pub domain: String,
}

impl std::fmt::Debug for NatsSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NatsSettings")
            .field("url", &self.url)
            .field("domain", &self.domain)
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
        let text = |key: &str| -> Result<Option<String>, ConfigError> {
            match raw.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(text)) => Ok(Some(text.clone())),
                Some(_) => Err(invalid(key, "expected a string")),
            }
        };
        Ok(Some(NatsDeclaration {
            url: text("url")?,
            seed: text("seed")?,
            domain: text("domain")?,
        }))
    }

    /// The settings a client connects to the local NATS server with, the
    /// seed resolved from `secrets.env`; refused while installation has not
    /// written them.
    pub fn nats(&self) -> Result<NatsSettings, ConfigError> {
        let declared = self
            .nats_declaration()?
            .ok_or_else(|| invalid("", "not declared; declare `nats` in the global layer"))?;
        let unwritten = |key: &str| invalid(key, "not written yet; run `instrukt install`");
        let url = declared.url.ok_or_else(|| unwritten("url"))?;
        if nats_loopback_port(&url).is_none() {
            return Err(invalid("url", "expected nats://127.0.0.1:<port>"));
        }
        let seed = self.secret(&declared.seed.ok_or_else(|| unwritten("seed"))?)?;
        let domain = declared.domain.ok_or_else(|| unwritten("domain"))?;
        Ok(NatsSettings { url, seed, domain })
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
