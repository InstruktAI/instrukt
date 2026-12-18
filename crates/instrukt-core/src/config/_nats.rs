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

/// Validation finding message for an invalid `nats.cluster.url` value, kept
/// secret-safe without echoing the rejected input.
pub(super) const NATS_CLUSTER_URL_EXPECTED: &str = "expected nats://<host>:<port> or tls://<host>:<port> without credentials, path, query, or fragment";

/// ECMA-262 Unicode-mode JSON Schema `pattern` aligned with
/// [`parse_nats_cluster_url`]: lowercase `nats://` or `tls://`, DNS/IPv4 or
/// RFC 3986 bracketed IPv6 host, and decimal port `1..=65535` without leading
/// zeros, credentials, path, query, fragment, whitespace, or control
/// characters.
pub(super) const NATS_CLUSTER_URL_PATTERN: &str = concat!(
    r"^(?:nats|tls)://(?:",
    r"[^/@:?#\[\]\\<>^|\s\u0000-\u001F\u007F-\u009F]+",
    r"|\[(?:",
    r"(?:[0-9A-Fa-f]{1,4}:){6}(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})",
    r"|::(?:[0-9A-Fa-f]{1,4}:){5}(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})",
    r"|(?:[0-9A-Fa-f]{1,4})?::(?:[0-9A-Fa-f]{1,4}:){4}(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})",
    r"|(?:(?:[0-9A-Fa-f]{1,4}:)?[0-9A-Fa-f]{1,4})?::(?:[0-9A-Fa-f]{1,4}:){3}(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})",
    r"|(?:(?:[0-9A-Fa-f]{1,4}:){0,2}[0-9A-Fa-f]{1,4})?::(?:[0-9A-Fa-f]{1,4}:){2}(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})",
    r"|(?:(?:[0-9A-Fa-f]{1,4}:){0,3}[0-9A-Fa-f]{1,4})?::[0-9A-Fa-f]{1,4}:(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})",
    r"|(?:(?:[0-9A-Fa-f]{1,4}:){0,4}[0-9A-Fa-f]{1,4})?::(?:[0-9A-Fa-f]{1,4}:[0-9A-Fa-f]{1,4}|(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?:\.(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])){3})",
    r"|(?:(?:[0-9A-Fa-f]{1,4}:){0,5}[0-9A-Fa-f]{1,4})?::[0-9A-Fa-f]{1,4}",
    r"|(?:(?:[0-9A-Fa-f]{1,4}:){0,6}[0-9A-Fa-f]{1,4})?::",
    r")\])",
    r":(?:6553[0-5]|655[0-2][0-9]|65[0-4][0-9]{2}|6[0-4][0-9]{3}|[1-5][0-9]{4}|[1-9][0-9]{0,3})$",
);

/// The transport declared for a cluster NATS endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NatsTransport {
    /// Plain TCP (`nats://<host>:<port>`).
    Plain,
    /// Explicit TLS-first TCP (`tls://<host>:<port>`), negotiating TLS before
    /// any NATS protocol exchange with certificate and hostname verification.
    TlsFirst,
}

/// A validated cluster NATS endpoint pairing its address with the explicit
/// transport declared by its scheme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NatsClusterEndpoint {
    url: String,
    transport: NatsTransport,
}

impl NatsClusterEndpoint {
    /// Validates `url` as a plain or explicit TLS-first cluster endpoint.
    pub fn parse(url: &str) -> Option<Self> {
        let transport = parse_nats_cluster_url(url)?;
        Some(Self {
            url: url.to_owned(),
            transport,
        })
    }

    /// The validated cluster endpoint address.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The explicit transport declared by this endpoint's scheme.
    pub fn transport(&self) -> NatsTransport {
        self.transport
    }
}

/// The client listener's port in a local NATS address, when it is one.
pub fn nats_loopback_port(url: &str) -> Option<u16> {
    url.strip_prefix(NATS_LOOPBACK_PREFIX)?
        .parse()
        .ok()
        .filter(|port| *port != 0)
}

/// Parses a cluster NATS endpoint address, returning its explicit transport:
/// `nats://<host>:<port>` (`Plain`) or `tls://<host>:<port>` (`TlsFirst`).
/// Rejects uppercase/unsupported schemes, credentials, paths, queries,
/// fragments, whitespace/control characters, leading-zero or out-of-range
/// ports, and malformed hosts.
pub fn parse_nats_cluster_url(url: &str) -> Option<NatsTransport> {
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) || url.contains(['@', '?', '#']) {
        return None;
    }
    let (transport, rest) = url
        .strip_prefix("nats://")
        .map(|rest| (NatsTransport::Plain, rest))
        .or_else(|| {
            url.strip_prefix("tls://")
                .map(|rest| (NatsTransport::TlsFirst, rest))
        })?;
    if rest.contains('/') {
        return None;
    }
    let (raw_host, raw_port) = rest.rsplit_once(':')?;
    if raw_host.is_empty()
        || raw_port.is_empty()
        || raw_port.starts_with('0')
        || !raw_port.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let parsed = url::Url::parse(url).ok()?;
    let valid = parsed.host().is_some()
        && parsed.path().is_empty()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.port().is_some_and(|port| port != 0);
    valid.then_some(transport)
}

/// Whether `url` is a valid plain or explicit TLS-first cluster NATS address.
pub fn is_nats_address(url: &str) -> bool {
    parse_nats_cluster_url(url).is_some()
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
    pub cluster: Option<NatsClusterEndpoint>,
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
            .ok_or_else(|| invalid("", "not written yet; run `instrukt install`"))?;
        let unwritten = |key: &str| invalid(key, "not written yet; run `instrukt install`");
        let local = declared.local_url.ok_or_else(|| unwritten("local.url"))?;
        if nats_loopback_port(&local).is_none() {
            return Err(invalid("local.url", "expected nats://127.0.0.1:<port>"));
        }
        let cluster = match declared.cluster_url.as_deref() {
            None => None,
            Some(url) => Some(
                NatsClusterEndpoint::parse(url)
                    .ok_or_else(|| invalid("cluster.url", NATS_CLUSTER_URL_EXPECTED))?,
            ),
        };
        let seed = self.secret(&declared.seed.ok_or_else(|| unwritten("seed"))?)?;
        Ok(NatsSettings {
            local,
            cluster,
            seed,
        })
    }

    /// Resolves `nats.seed` from machine `secrets.env` without requiring a local
    /// NATS server declaration (used by cluster-only TLS clients such as product
    /// feedback ingress and curation).
    pub fn nats_seed(&self) -> Result<String, ConfigError> {
        let declared = self
            .nats_declaration()?
            .ok_or_else(|| invalid("", "not written yet; run `instrukt install`"))?;
        let seed_ref = declared
            .seed
            .ok_or_else(|| invalid("seed", "not written yet; run `instrukt install`"))?;
        self.secret(&seed_ref)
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

#[cfg(test)]
mod tests {
    use super::{
        NatsClusterEndpoint, NatsTransport, is_nats_address, nats_loopback_port,
        parse_nats_cluster_url,
    };

    #[test]
    fn parse_nats_cluster_url_admits_plain_and_tls_first_hosts_and_boundary_ports() {
        let cases = [
            ("nats://cluster.example.test:4222", NatsTransport::Plain),
            ("tls://nats.example.test:443", NatsTransport::TlsFirst),
            ("nats://127.0.0.1:1", NatsTransport::Plain),
            ("tls://192.0.2.10:65535", NatsTransport::TlsFirst),
            ("tls://[::1]:443", NatsTransport::TlsFirst),
            ("nats://[2001:db8::1]:4222", NatsTransport::Plain),
            ("tls://[::ffff:127.0.0.1]:443", NatsTransport::TlsFirst),
        ];
        for (url, expected) in cases {
            assert_eq!(parse_nats_cluster_url(url), Some(expected), "{url}");
            assert!(is_nats_address(url), "{url}");
            let endpoint = NatsClusterEndpoint::parse(url);
            assert!(endpoint.is_some(), "{url}");
            if let Some(endpoint) = endpoint {
                assert_eq!(endpoint.url(), url);
                assert_eq!(endpoint.transport(), expected);
            }
        }
    }

    #[test]
    fn parse_nats_cluster_url_rejects_malformed_credential_bearing_and_unsupported_inputs() {
        let invalid = [
            "",
            "nats.example.test:443",
            "http://nats.example.test:443",
            "https://nats.example.test:443",
            "ws://nats.example.test:443",
            "wss://nats.example.test:443",
            "nats+tls://nats.example.test:443",
            "TLS://nats.example.test:443",
            "NATS://cluster.example.test:4222",
            "tls://nats.example.test",
            "nats://cluster.example.test",
            "tls://nats.example.test:0",
            "tls://nats.example.test:65536",
            "tls://nats.example.test:0443",
            "nats://cluster.example.test:04222",
            "tls://:443",
            "tls://user:pass@nats.example.test:443",
            "nats://@cluster.example.test:4222",
            "tls://nats.example.test:443/",
            "tls://nats.example.test:443/path",
            "tls://nats.example.test:443?k=v",
            "tls://nats.example.test:443#frag",
            "tls://nats.example.test:443 ",
            " tls://nats.example.test:443",
            "tls://nats example.test:443",
            "tls://nats.example.test:443\n",
            "tls://nats\u{0000}.example.test:443",
            "tls://[::1]",
            "tls://::1:443",
            "tls://[]:443",
            "tls://[:::]:443",
            "tls://[not-ipv6]:443",
            "tls://[1:2:3:4:5:6:7:8:9]:443",
            "tls://[::1:443",
        ];
        for url in invalid {
            assert_eq!(parse_nats_cluster_url(url), None, "{url:?}");
            assert!(!is_nats_address(url), "{url:?}");
            assert_eq!(NatsClusterEndpoint::parse(url), None, "{url:?}");
        }
    }

    #[test]
    fn nats_loopback_port_remains_plain_loopback_only() {
        assert_eq!(nats_loopback_port("nats://127.0.0.1:4222"), Some(4222));
        assert_eq!(nats_loopback_port("tls://127.0.0.1:4222"), None);
        assert_eq!(nats_loopback_port("nats://127.0.0.1:0"), None);
    }
}
