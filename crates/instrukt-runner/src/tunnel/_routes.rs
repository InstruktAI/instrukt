//! Pure pre-API route, hostname, and Cloudflare ingress rule validation and
//! reconciliation (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::TunnelError;

/// Exact Cloudflare Go-regex path expression matching `/hooks/inbound/*`.
pub const INBOUND_WEBHOOK_PATH_REGEX: &str = "^/hooks/inbound/";

/// Catch-all fail-closed service target terminating every company tunnel config.
pub const CATCH_ALL_404_SERVICE: &str = "http_status:404";

/// Maximum length of a hosted company label so `in-<company>` fits the 63-byte
/// DNS label ceiling.
const MAX_COMPANY_LABEL_LEN: usize = 60;

/// One declared public connector route mapping a literal path prefix to a
/// guest-local loopback port.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorRoute {
    pub prefix: String,
    pub port: u16,
}

impl ConnectorRoute {
    /// Parses `<prefix>=<port>` (for example `/chat=8790`).
    pub fn parse_spec(raw: &str) -> Result<Self, TunnelError> {
        let Some((prefix_raw, port_raw)) = raw.split_once('=') else {
            return Err(TunnelError::InvalidInput(format!(
                "invalid connector route `{raw}`: expected `<prefix>=<port>` such as `/chat=8790`"
            )));
        };
        let port: u16 = port_raw.parse().map_err(|_| {
            TunnelError::InvalidInput(format!(
                "invalid connector route `{raw}`: port must be a TCP port from 1 to 65535"
            ))
        })?;
        let route = Self {
            prefix: prefix_raw.to_owned(),
            port,
        };
        validate_connector_route(&route)?;
        Ok(route)
    }

    /// Anchored, segment-bounded Cloudflare Go-regex for this literal prefix,
    /// escaping literal dots so `.` never acts as a regex wildcard.
    pub fn path_regex(&self) -> String {
        let escaped = self.prefix.replace('.', r"\.");
        format!("^{escaped}(/|$)")
    }

    /// Strict guest-loopback origin URL for this connector port.
    pub fn loopback_service(&self) -> String {
        loopback_service_url(self.port)
    }
}

/// One Cloudflare Tunnel ingress rule in `config.ingress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngressRule {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub service: String,
}

/// Formats the strict guest-loopback HTTP origin for `port`.
pub fn loopback_service_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// Deterministic Cloudflare Tunnel name for a hosted or graduated company.
pub fn tunnel_name_for_company(company: &str) -> String {
    format!("instrukt-company-{company}")
}

/// Validates a DNS-safe company short name (`[a-z0-9-]`, 1..=60 chars, no
/// leading or trailing hyphen).
pub fn validate_company_label(raw: &str) -> Result<String, TunnelError> {
    if raw.is_empty() || raw.len() > MAX_COMPANY_LABEL_LEN {
        return Err(TunnelError::InvalidInput(format!(
            "company label must be 1 to {MAX_COMPANY_LABEL_LEN} lowercase DNS characters (`[a-z0-9-]`), got length {}",
            raw.len()
        )));
    }
    if raw.starts_with('-')
        || raw.ends_with('-')
        || !raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(TunnelError::InvalidInput(format!(
            "company label `{raw}` must contain only lowercase ASCII letters, digits, and interior hyphens"
        )));
    }
    Ok(raw.to_owned())
}

/// Validates a lowercase DNS zone name (at least two labels, no scheme/path/port).
pub fn validate_zone_name(raw: &str) -> Result<String, TunnelError> {
    validate_fqdn(raw, "zone")
}

/// Resolves and validates the public company hostname within `zone`.
/// Defaults to `in-<company>.<zone>` when `custom` is omitted.
pub fn resolve_hostname(
    company: &str,
    zone: &str,
    custom: Option<&str>,
) -> Result<String, TunnelError> {
    let company = validate_company_label(company)?;
    let zone = validate_zone_name(zone)?;
    match custom {
        None => {
            let candidate = format!("in-{company}.{zone}");
            validate_fqdn(&candidate, "hostname")
        }
        Some(raw) => {
            let host = validate_fqdn(raw, "hostname")?;
            let suffix = format!(".{zone}");
            if host != zone && !host.ends_with(&suffix) {
                return Err(TunnelError::InvalidInput(format!(
                    "hostname `{host}` does not belong to zone `{zone}`"
                )));
            }
            Ok(host)
        }
    }
}

/// Validates a non-zero TCP port number.
pub fn validate_port(port: u16, label: &str) -> Result<u16, TunnelError> {
    if port == 0 {
        return Err(TunnelError::InvalidInput(format!(
            "{label} must be a TCP port from 1 to 65535 (got 0)"
        )));
    }
    Ok(port)
}

/// Validates a single literal connector route prefix and loopback port before
/// any Cloudflare API call.
pub fn validate_connector_route(route: &ConnectorRoute) -> Result<(), TunnelError> {
    validate_port(route.port, "connector port")?;
    validate_literal_prefix(&route.prefix)?;
    Ok(())
}

/// Validates a slice of connector routes, rejecting duplicates and parent/child
/// overlapping prefixes.
pub fn validate_connector_routes(routes: &[ConnectorRoute]) -> Result<(), TunnelError> {
    for route in routes {
        validate_connector_route(route)?;
    }
    for (i, a) in routes.iter().enumerate() {
        for b in &routes[i + 1..] {
            if prefixes_conflict(&a.prefix, &b.prefix) {
                return Err(TunnelError::InvalidInput(format!(
                    "conflicting connector route prefixes `{}` and `{}`",
                    a.prefix, b.prefix
                )));
            }
        }
    }
    Ok(())
}

/// Reconciles `existing` Cloudflare ingress rules with the desired loopback
/// receiver port and declared connector routes for `hostname`.
///
/// Refuses to proceed if `existing` contains any rule for a different hostname,
/// a non-loopback origin, an unrecognized path expression, or a missing
/// catch-all `http_status:404` terminator.
///
/// Returns `(merged_rules, changed)`.
pub fn merge_ingress_rules(
    hostname: &str,
    receiver_port: u16,
    declared_routes: &[ConnectorRoute],
    existing: &[IngressRule],
) -> Result<(Vec<IngressRule>, bool), TunnelError> {
    validate_port(receiver_port, "receiver port")?;
    validate_connector_routes(declared_routes)?;

    let mut connector_map: BTreeMap<String, u16> = BTreeMap::new();

    if !existing.is_empty() {
        let Some((last, head)) = existing.split_last() else {
            return Err(TunnelError::UnexpectedRemoteRule(
                "existing ingress configuration is malformed".into(),
            ));
        };
        if last.hostname.is_some() || last.path.is_some() || last.service != CATCH_ALL_404_SERVICE {
            return Err(TunnelError::UnexpectedRemoteRule(
                "existing tunnel configuration does not terminate with fail-closed `http_status:404`"
                    .into(),
            ));
        }
        for rule in head {
            if rule.hostname.as_deref() != Some(hostname) {
                return Err(TunnelError::UnexpectedRemoteRule(
                    "existing tunnel configuration contains a rule for another or missing hostname"
                        .into(),
                ));
            }
            let Some(port) = parse_loopback_service_port(&rule.service) else {
                return Err(TunnelError::UnexpectedRemoteRule(
                    "existing tunnel configuration contains a non-loopback or unsupported service origin"
                        .into(),
                ));
            };
            let Some(path) = rule.path.as_deref() else {
                return Err(TunnelError::UnexpectedRemoteRule(
                    "existing tunnel configuration contains an unbounded hostname-wide rule".into(),
                ));
            };
            if path == INBOUND_WEBHOOK_PATH_REGEX {
                continue;
            }
            let Some(prefix) = parse_connector_path_regex(path) else {
                return Err(TunnelError::UnexpectedRemoteRule(format!(
                    "existing tunnel configuration contains unrecognized path rule `{path}`"
                )));
            };
            if connector_map.insert(prefix.clone(), port).is_some() {
                return Err(TunnelError::UnexpectedRemoteRule(format!(
                    "existing tunnel configuration contains duplicate connector prefix `{prefix}`"
                )));
            }
        }
    }

    for route in declared_routes {
        for retained_prefix in connector_map.keys() {
            if retained_prefix != &route.prefix && prefixes_conflict(retained_prefix, &route.prefix)
            {
                return Err(TunnelError::InvalidInput(format!(
                    "connector route `{}` conflicts with existing tunnel route `{retained_prefix}`",
                    route.prefix
                )));
            }
        }
        connector_map.insert(route.prefix.clone(), route.port);
    }

    let mut merged = Vec::with_capacity(connector_map.len() + 2);
    merged.push(IngressRule {
        hostname: Some(hostname.to_owned()),
        path: Some(INBOUND_WEBHOOK_PATH_REGEX.to_owned()),
        service: loopback_service_url(receiver_port),
    });
    for (prefix, port) in connector_map {
        let route = ConnectorRoute { prefix, port };
        merged.push(IngressRule {
            hostname: Some(hostname.to_owned()),
            path: Some(route.path_regex()),
            service: route.loopback_service(),
        });
    }
    merged.push(IngressRule {
        hostname: None,
        path: None,
        service: CATCH_ALL_404_SERVICE.to_owned(),
    });

    let changed = merged != existing;
    Ok((merged, changed))
}

fn validate_fqdn(raw: &str, label: &str) -> Result<String, TunnelError> {
    if raw.is_empty() || raw.len() > 253 || raw.starts_with('.') || raw.ends_with('.') {
        return Err(TunnelError::InvalidInput(format!(
            "{label} `{raw}` must be a lowercase DNS name without leading or trailing dots"
        )));
    }
    let labels: Vec<&str> = raw.split('.').collect();
    if labels.len() < 2 {
        return Err(TunnelError::InvalidInput(format!(
            "{label} `{raw}` must be a fully qualified domain name with at least two labels"
        )));
    }
    for part in labels {
        if part.is_empty()
            || part.len() > 63
            || part.starts_with('-')
            || part.ends_with('-')
            || !part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(TunnelError::InvalidInput(format!(
                "{label} `{raw}` contains invalid DNS label `{part}`"
            )));
        }
    }
    Ok(raw.to_owned())
}

fn validate_literal_prefix(prefix: &str) -> Result<(), TunnelError> {
    if !prefix.starts_with('/') || prefix == "/" || prefix.ends_with('/') {
        return Err(TunnelError::InvalidInput(format!(
            "connector route prefix `{prefix}` must start with `/` and name a non-root literal path without a trailing slash"
        )));
    }
    if prefix.contains("//") || prefix.contains('%') {
        return Err(TunnelError::InvalidInput(format!(
            "connector route prefix `{prefix}` must not contain empty segments or percent-encoding"
        )));
    }
    for segment in prefix[1..].split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(TunnelError::InvalidInput(format!(
                "connector route prefix `{prefix}` must not contain `.` or `..` path segments"
            )));
        }
        if !segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(TunnelError::InvalidInput(format!(
                "connector route prefix `{prefix}` must be a literal path (`[A-Za-z0-9._/-]` only; regex metacharacters and query syntax are rejected)"
            )));
        }
    }
    if prefixes_conflict(prefix, "/hooks") || prefixes_conflict(prefix, "/_instrukt") {
        return Err(TunnelError::InvalidInput(format!(
            "connector route prefix `{prefix}` overlaps reserved instrukt namespace (`/hooks/*` or `/_instrukt/*`)"
        )));
    }
    Ok(())
}

fn prefixes_conflict(a: &str, b: &str) -> bool {
    a == b || is_segment_prefix(a, b) || is_segment_prefix(b, a)
}

fn is_segment_prefix(parent: &str, child: &str) -> bool {
    child
        .strip_prefix(parent)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn parse_loopback_service_port(service: &str) -> Option<u16> {
    let port_str = service.strip_prefix("http://127.0.0.1:")?;
    if !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = port_str.parse().ok()?;
    (port != 0).then_some(port)
}

pub(super) fn parse_connector_path_regex(path: &str) -> Option<String> {
    let raw = path.strip_prefix('^')?.strip_suffix("(/|$)")?;
    // Reject unescaped `.` and any backslash escape other than `\.`.
    let mut prefix = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('.') => prefix.push('.'),
                _ => return None,
            },
            '.' => return None,
            other => prefix.push(other),
        }
    }
    validate_literal_prefix(&prefix).ok()?;
    Some(prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_default_and_custom_hostnames_within_zone() {
        assert_eq!(
            resolve_hostname("acme", "instrukt.ai", None).unwrap(),
            "in-acme.instrukt.ai"
        );
        assert_eq!(
            resolve_hostname("acme", "acme.example", Some("ingress.acme.example")).unwrap(),
            "ingress.acme.example"
        );
        assert!(resolve_hostname("acme", "instrukt.ai", Some("in-acme.other.example")).is_err());
        assert!(resolve_hostname("ACME", "instrukt.ai", None).is_err());
        assert!(resolve_hostname("acme_corp", "instrukt.ai", None).is_err());
        assert!(resolve_hostname("-acme", "instrukt.ai", None).is_err());
    }

    #[test]
    fn rejects_unsafe_or_reserved_connector_routes_before_api() {
        for bad in [
            "/=8790",
            "chat=8790",
            "/chat/=8790",
            "/chat//v1=8790",
            "/chat/../secret=8790",
            "/chat%2f=8790",
            "/chat.*=8790",
            "/chat?a=1=8790",
            "/hooks=8790",
            "/hooks/inbound=8790",
            "/hooks/inbound/custom=8790",
            "/_instrukt=8790",
            "/_instrukt/receiver=8790",
            "/chat=0",
        ] {
            assert!(
                ConnectorRoute::parse_spec(bad).is_err(),
                "expected `{bad}` to be rejected"
            );
        }

        let valid = ConnectorRoute::parse_spec("/chat=8790").unwrap();
        assert_eq!(valid.path_regex(), "^/chat(/|$)");
        assert_eq!(valid.loopback_service(), "http://127.0.0.1:8790");

        let dotted = ConnectorRoute::parse_spec("/v1.0/chat=8791").unwrap();
        assert_eq!(dotted.path_regex(), r"^/v1\.0/chat(/|$)");
        assert_eq!(
            parse_connector_path_regex(&dotted.path_regex()).as_deref(),
            Some("/v1.0/chat")
        );
        assert!(parse_connector_path_regex("^/v1.0/chat(/|$)").is_none());
    }

    #[test]
    fn merges_routes_idempotently_and_refuses_foreign_or_non_loopback_rules() {
        let host = "in-acme.example.com";
        let (initial, changed) = merge_ingress_rules(host, 8787, &[], &[]).unwrap();
        assert!(changed);
        assert_eq!(initial.len(), 2);
        assert_eq!(initial[0].path.as_deref(), Some("^/hooks/inbound/"));
        assert_eq!(initial[0].service, "http://127.0.0.1:8787");
        assert_eq!(initial[1].service, "http_status:404");

        // Re-running with identical inputs reports unchanged.
        let (again, changed) = merge_ingress_rules(host, 8787, &[], &initial).unwrap();
        assert!(!changed);
        assert_eq!(again, initial);

        // Adding `/chat=8790` preserves `/hooks/inbound/` and 404 catch-all.
        let chat = ConnectorRoute::parse_spec("/chat=8790").unwrap();
        let (with_chat, changed) = merge_ingress_rules(host, 8787, &[chat], &initial).unwrap();
        assert!(changed);
        assert_eq!(with_chat.len(), 3);
        assert_eq!(with_chat[1].path.as_deref(), Some("^/chat(/|$)"));
        assert_eq!(with_chat[1].service, "http://127.0.0.1:8790");
        assert_eq!(with_chat[2].service, "http_status:404");

        // Re-running without repeating `/chat` preserves the existing recognized connector route.
        let (retained, changed) = merge_ingress_rules(host, 8787, &[], &with_chat).unwrap();
        assert!(!changed);
        assert_eq!(retained, with_chat);

        // Foreign non-loopback rule in existing remote config is refused.
        let foreign = vec![
            IngressRule {
                hostname: Some(host.into()),
                path: Some("^/evil(/|$)".into()),
                service: "http://10.0.0.5:8080".into(),
            },
            IngressRule {
                hostname: None,
                path: None,
                service: "http_status:404".into(),
            },
        ];
        assert!(merge_ingress_rules(host, 8787, &[], &foreign).is_err());

        // Overlapping prefix against retained route is refused.
        let overlap = ConnectorRoute::parse_spec("/chat/v2=8791").unwrap();
        assert!(merge_ingress_rules(host, 8787, &[overlap], &with_chat).is_err());
    }
}
