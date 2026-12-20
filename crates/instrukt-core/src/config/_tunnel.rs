//! Global outbound Cloudflare Tunnel configuration (`ingress.tunnel` in
//! `~/.instrukt/instrukt.yaml`)
//! (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`).

use std::fmt;

use serde_yaml_ng::Value;

use super::_conversation_routes::https_ingress_url_admitted;
use super::_error::{ConfigError, Finding, FindingKind};
use super::_interpolate::{join, key_text};
use super::_layer::{Layer, inspected, read};
use super::_schema::{KeyFinding, NON_BLANK_PATTERN, global_secret_field, schema_for};
use super::_secrets::{SecretSnapshot, SecretSource, SecretValue, reference};
use crate::home::Home;
use crate::machine::MachineId;

/// Dotted key of the global outbound tunnel declaration.
pub const INGRESS_TUNNEL_KEY: &str = "ingress.tunnel";

/// Default pinned multi-architecture `cloudflared` image tag.
pub const DEFAULT_TUNNEL_IMAGE: &str = "cloudflare/cloudflared:2026.12.2";

/// Default loopback metrics/readiness port bound inside the guest (`127.0.0.1`).
pub const DEFAULT_TUNNEL_METRICS_PORT: u16 = 20241;

const REQUIRED_FIELDS: [&str; 1] = ["token"];
const OPTIONAL_FIELDS: [&str; 2] = ["image", "metrics_port"];

/// Validated, admitted global outbound Cloudflare Tunnel configuration with its
/// resolved protected token held solely for tunnel execution. Never implements
/// `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct TunnelConfig {
    pub computer: MachineId,
    pub port: u16,
    pub url: String,
    pub token: SecretValue,
    pub image: String,
    pub metrics_port: u16,
}

impl fmt::Debug for TunnelConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TunnelConfig")
            .field("computer", &self.computer)
            .field("port", &self.port)
            .field("url", &self.url)
            .field("token", &self.token)
            .field("image", &self.image)
            .field("metrics_port", &self.metrics_port)
            .finish()
    }
}

/// Three-state admission result for the machine's global `ingress.tunnel` declaration.
#[derive(Debug, Clone)]
pub enum TunnelAdmission {
    /// Global layer has no `ingress.tunnel` declaration (or global layer does not exist).
    Unconfigured,
    /// Global `ingress.tunnel` declaration validated and resolved its protected token.
    Admitted(Box<TunnelConfig>),
    /// Global `ingress.tunnel` declaration is present but invalid or missing required secrets/prerequisites.
    Withheld(Vec<Finding>),
}

/// Whether `finding` withholds outbound tunnel admission while leaving unrelated
/// capabilities admitted.
pub fn withholds_tunnel(finding: &Finding) -> bool {
    finding.key == INGRESS_TUNNEL_KEY || finding.key.starts_with("ingress.tunnel.")
}

/// Whether the global layer carries a non-null `ingress.tunnel` mapping needing
/// a machine-local secret snapshot during validation.
pub(super) fn needs_secret_snapshot(global: &Value) -> bool {
    global
        .get("ingress")
        .and_then(|ingress| ingress.get("tunnel"))
        .is_some_and(|v| !v.is_null())
}

/// Inspects the global layer's `ingress.tunnel` declaration directly without
/// loading `agents.yaml` or published projects.
pub fn inspect_global_tunnel(home: &Home) -> Result<TunnelAdmission, ConfigError> {
    let path = home.global_config();
    let Some(doc) = read(&path)? else {
        return Ok(TunnelAdmission::Unconfigured);
    };
    let global = inspected(&Layer::Global, &path, doc.value)?;
    let Some(ingress) = global.get("ingress").filter(|value| !value.is_null()) else {
        return Ok(TunnelAdmission::Unconfigured);
    };
    let Some(raw) = ingress.get("tunnel").filter(|value| !value.is_null()) else {
        return Ok(TunnelAdmission::Unconfigured);
    };
    let secrets = SecretSnapshot::read(home, &SecretSource::Machine);
    let mut key_findings = Vec::new();
    check(raw, INGRESS_TUNNEL_KEY, &mut key_findings);
    check_prerequisites(&global, &secrets, &mut key_findings);
    if !key_findings.is_empty() {
        let findings = key_findings
            .into_iter()
            .map(|finding| finding.into_finding(path.clone()))
            .collect();
        return Ok(TunnelAdmission::Withheld(findings));
    }
    let config = parse_with_secrets(&global, raw, &secrets)?;
    Ok(TunnelAdmission::Admitted(Box::new(config)))
}

/// Redacts non-reference literal credentials under `ingress.tunnel.token`
/// before display or interpolation.
pub(super) fn redact(value: &mut Value) {
    let Some(tunnel) = value
        .get_mut("ingress")
        .and_then(Value::as_mapping_mut)
        .and_then(|ingress| ingress.get_mut("tunnel"))
        .and_then(Value::as_mapping_mut)
    else {
        return;
    };
    if let Some(entry) = tunnel.get_mut("token")
        && !entry.as_str().is_some_and(super::is_secret_reference)
    {
        *entry = Value::String("<protected-file reference>".into());
    }
}

/// Validates the shape of `ingress.tunnel` at `path`.
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    for required in REQUIRED_FIELDS {
        if !map.get(required).is_some_and(|v| !v.is_null()) {
            out.push(KeyFinding::new(
                &join(path, required),
                FindingKind::Missing,
                "missing",
            ));
        }
    }
    for (key, field_value) in map {
        let name = key_text(key);
        let child = join(path, &name);
        if !REQUIRED_FIELDS.contains(&name.as_str()) && !OPTIONAL_FIELDS.contains(&name.as_str()) {
            out.push(KeyFinding::new(
                &child,
                FindingKind::UnknownKey,
                "unknown key",
            ));
            continue;
        }
        if field_value.is_null() {
            continue;
        }
        match name.as_str() {
            "token" if !field_value.as_str().is_some_and(|s| reference(s).is_some()) => {
                out.push(KeyFinding::new(
                    &child,
                    FindingKind::InvalidValue,
                    "tunnel token must be an exact `${NAME}` secret reference into `~/.instrukt/secrets.env`; store the value with `instrukt secrets set <NAME> --from-file <path>`",
                ));
            }
            "image" if !field_value.as_str().is_some_and(valid_pinned_image) => {
                out.push(KeyFinding::new(
                    &child,
                    FindingKind::InvalidValue,
                    "expected a non-empty pinned container image reference with an explicit tag or digest (never `:latest` or whitespace)",
                ));
            }
            "metrics_port"
                if field_value
                    .as_u64()
                    .is_none_or(|n| n == 0 || u16::try_from(n).is_err()) =>
            {
                out.push(KeyFinding::new(
                    &child,
                    FindingKind::InvalidValue,
                    "expected a TCP port from 1 to 65535",
                ));
            }
            _ => {}
        }
    }
}

/// Checks prerequisites (`ingress.computer`, `ingress.port`, strict `https://`
/// `ingress.url`) and machine-local secret resolution for `ingress.tunnel`.
pub(super) fn check_prerequisites(
    global: &Value,
    secrets: &SecretSnapshot,
    out: &mut Vec<KeyFinding>,
) {
    let Some(ingress) = global.get("ingress").and_then(Value::as_mapping) else {
        return;
    };
    let Some(tunnel) = ingress
        .get("tunnel")
        .filter(|v| !v.is_null())
        .and_then(Value::as_mapping)
    else {
        return;
    };
    if ingress
        .get("computer")
        .and_then(Value::as_str)
        .and_then(MachineId::parse)
        .is_none()
    {
        out.push(KeyFinding::new(
            INGRESS_TUNNEL_KEY,
            FindingKind::Missing,
            "requires `ingress.computer` naming the designated ingress computer",
        ));
    }
    if ingress
        .get("port")
        .and_then(Value::as_u64)
        .is_none_or(|n| n == 0 || u16::try_from(n).is_err())
    {
        out.push(KeyFinding::new(
            INGRESS_TUNNEL_KEY,
            FindingKind::Missing,
            "requires `ingress.port` (TCP port 1 to 65535, matching `--receiver-port` on `instrukt ingress provision`, default 8787) so the loopback webhook receiver listens behind the tunnel",
        ));
    }
    let url_ok = ingress
        .get("url")
        .and_then(Value::as_str)
        .is_some_and(https_ingress_url_admitted);
    if !url_ok {
        out.push(KeyFinding::new(
            INGRESS_TUNNEL_KEY,
            FindingKind::InvalidValue,
            "requires a strictly `https://` `ingress.url` without path, query, fragment, or embedded credentials",
        ));
    }
    if let Some(ref_text) = tunnel.get("token").and_then(Value::as_str)
        && let Some(var_name) = reference(ref_text)
        && let Err(error) = secrets.resolve(ref_text)
    {
        out.push(KeyFinding::new(
            &join(INGRESS_TUNNEL_KEY, "token"),
            FindingKind::Missing,
            format!("{error}; store it with `instrukt secrets set {var_name} --from-file <path>`"),
        ));
    }
}

fn valid_pinned_image(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed != raw || raw.chars().any(char::is_whitespace) {
        return false;
    }
    if let Some((name, digest)) = raw.split_once('@') {
        return !name.is_empty() && digest.starts_with("sha256:") && digest.len() > 7;
    }
    let last_segment = raw.rsplit('/').next().unwrap_or(raw);
    let Some((name, tag)) = last_segment.split_once(':') else {
        return false;
    };
    !name.is_empty() && !tag.is_empty() && !tag.eq_ignore_ascii_case("latest")
}

/// Outbound-only Cloudflare Tunnel settings for an isolated ingress computer (global layer only).
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct TunnelWire {
    /// Scoped per-company Cloudflare Tunnel token
    #[schemars(transform = global_secret_field)]
    token: String,
    /// Optional pinned multi-architecture `cloudflared` container image (never `:latest`).
    #[serde(default)]
    #[schemars(regex(pattern = NON_BLANK_PATTERN), extend("default" = DEFAULT_TUNNEL_IMAGE))]
    image: Option<String>,
    /// Optional loopback-only (`127.0.0.1`) `cloudflared` metrics and `/ready` health port.
    #[serde(default)]
    #[schemars(range(min = 1, max = 65535), extend("default" = DEFAULT_TUNNEL_METRICS_PORT))]
    metrics_port: Option<u16>,
}

/// JSON Schema describing `ingress.tunnel` in the global layer.
pub(super) fn json_schema() -> serde_json::Value {
    schema_for::<TunnelWire>()
}

fn parse_with_secrets(
    global: &Value,
    raw: &Value,
    secrets: &SecretSnapshot,
) -> Result<TunnelConfig, ConfigError> {
    let wire: TunnelWire =
        serde_yaml_ng::from_value(raw.clone()).map_err(|_| ConfigError::InvalidValue {
            key: INGRESS_TUNNEL_KEY.into(),
            message: "expected a valid ingress.tunnel mapping".into(),
        })?;
    let computer = global
        .get("ingress")
        .and_then(|ingress| ingress.get("computer"))
        .and_then(Value::as_str)
        .and_then(MachineId::parse)
        .ok_or_else(|| ConfigError::InvalidValue {
            key: INGRESS_TUNNEL_KEY.into(),
            message: "requires `ingress.computer`".into(),
        })?;
    let port = global
        .get("ingress")
        .and_then(|ingress| ingress.get("port"))
        .and_then(Value::as_u64)
        .filter(|&n| n > 0)
        .and_then(|n| u16::try_from(n).ok())
        .ok_or_else(|| ConfigError::InvalidValue {
            key: INGRESS_TUNNEL_KEY.into(),
            message: "requires `ingress.port` (1 to 65535)".into(),
        })?;
    let url = global
        .get("ingress")
        .and_then(|ingress| ingress.get("url"))
        .and_then(Value::as_str)
        .filter(|value| https_ingress_url_admitted(value))
        .ok_or_else(|| ConfigError::InvalidValue {
            key: INGRESS_TUNNEL_KEY.into(),
            message: "requires a strictly `https://` `ingress.url`".into(),
        })?
        .to_owned();
    let raw_token = secrets.resolve(&wire.token)?;
    let trimmed_token = raw_token.trim();
    if trimmed_token.is_empty() {
        return Err(ConfigError::InvalidValue {
            key: join(INGRESS_TUNNEL_KEY, "token"),
            message: "resolved tunnel token must not be empty".into(),
        });
    }
    let token = SecretValue::new(trimmed_token.to_owned());
    let image = wire
        .image
        .unwrap_or_else(|| DEFAULT_TUNNEL_IMAGE.to_owned());
    let metrics_port = wire.metrics_port.unwrap_or(DEFAULT_TUNNEL_METRICS_PORT);
    Ok(TunnelConfig {
        computer,
        port,
        url,
        token,
        image,
        metrics_port,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home() -> (tempfile::TempDir, Home) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root()).unwrap();
        (dir, home)
    }

    fn write_secret(home: &Home, name: &str, value: &str) {
        let path = home.secrets_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{name}={value}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    #[test]
    fn valid_pinned_image_requires_explicit_non_latest_tag_or_digest() {
        assert!(valid_pinned_image(DEFAULT_TUNNEL_IMAGE));
        assert!(valid_pinned_image(
            "cloudflare/cloudflared@sha256:0123456789abcdef"
        ));
        assert!(!valid_pinned_image("cloudflare/cloudflared"));
        assert!(!valid_pinned_image("cloudflare/cloudflared:latest"));
        assert!(!valid_pinned_image("cloudflare/cloudflared:LATEST"));
        assert!(!valid_pinned_image(""));
        assert!(!valid_pinned_image("cloudflare/cloudflared:2026.12.2 "));
    }

    #[test]
    fn literal_token_is_rejected_and_redacted() {
        let mut doc: Value = serde_yaml_ng::from_str(
            "ingress:\n  tunnel:\n    token: eyJhbGciOiJIUzI1NiJ9.literal\n",
        )
        .unwrap();
        let mut findings = Vec::new();
        check(&doc["ingress"]["tunnel"], INGRESS_TUNNEL_KEY, &mut findings);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].key, "ingress.tunnel.token");
        redact(&mut doc);
        assert_eq!(
            doc["ingress"]["tunnel"]["token"].as_str(),
            Some("<protected-file reference>")
        );
    }

    #[test]
    fn inspect_global_tunnel_returns_unconfigured_when_absent() {
        let (_dir, home) = temp_home();
        assert!(matches!(
            inspect_global_tunnel(&home).unwrap(),
            TunnelAdmission::Unconfigured
        ));
        std::fs::write(
            home.global_config(),
            format!("schema_version: {}\n", super::super::GLOBAL_SCHEMA_VERSION),
        )
        .unwrap();
        assert!(matches!(
            inspect_global_tunnel(&home).unwrap(),
            TunnelAdmission::Unconfigured
        ));
    }

    #[test]
    fn inspect_global_tunnel_admits_valid_declaration_and_redacts_debug() {
        let (_dir, home) = temp_home();
        write_secret(&home, "CF_TUNNEL_TOKEN", "secret-tunnel-token-xyz");
        std::fs::write(
            home.global_config(),
            format!(
                "schema_version: {}\ningress:\n  computer: 0123456789abcdef0123456789abcdef\n  port: 8787\n  url: https://in-acme.example.com\n  tunnel:\n    token: ${{CF_TUNNEL_TOKEN}}\n",
                super::super::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let TunnelAdmission::Admitted(cfg) = inspect_global_tunnel(&home).unwrap() else {
            panic!("expected admitted tunnel config");
        };
        assert_eq!(cfg.computer.as_str(), "0123456789abcdef0123456789abcdef");
        assert_eq!(cfg.port, 8787);
        assert_eq!(cfg.url, "https://in-acme.example.com");
        assert_eq!(cfg.token.expose(), "secret-tunnel-token-xyz");
        assert_eq!(cfg.image, DEFAULT_TUNNEL_IMAGE);
        assert_eq!(cfg.metrics_port, DEFAULT_TUNNEL_METRICS_PORT);
        let debug = format!("{cfg:?}");
        assert!(!debug.contains("secret-tunnel-token-xyz"));
    }

    #[test]
    fn inspect_global_tunnel_withholds_missing_prerequisites_and_unresolved_secret() {
        let (_dir, home) = temp_home();
        std::fs::write(
            home.global_config(),
            format!(
                "schema_version: {}\ningress:\n  url: http://in-acme.example.com\n  tunnel:\n    token: ${{MISSING_TUNNEL_TOKEN}}\n    image: cloudflare/cloudflared:latest\n    metrics_port: 0\n",
                super::super::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let TunnelAdmission::Withheld(findings) = inspect_global_tunnel(&home).unwrap() else {
            panic!("expected withheld tunnel config");
        };
        let keys: Vec<&str> = findings.iter().map(|f| f.key.as_str()).collect();
        assert!(keys.contains(&"ingress.tunnel.image"), "keys: {keys:?}");
        assert!(
            keys.contains(&"ingress.tunnel.metrics_port"),
            "keys: {keys:?}"
        );
        assert!(keys.contains(&"ingress.tunnel.token"), "keys: {keys:?}");
        assert!(keys.contains(&"ingress.tunnel"), "keys: {keys:?}");
        assert!(
            findings
                .iter()
                .any(|f| f.message.contains("`ingress.port`")),
            "expected missing ingress.port finding: {findings:?}"
        );
    }
}
