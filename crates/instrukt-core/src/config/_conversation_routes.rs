//! Global inbound conversation routes (`ingress.conversations`): pairs one
//! opaque route token with a push connector's destination (`computer`,
//! `company`, `connector`), exact public provider `registration`, and optional
//! reciprocal XKey pairing when `computer != ingress.computer`.
//!
//! Configuration validates every route against the installed push connector
//! declarations without naming any specific provider.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub use instrukt_connector::canonical_registration;
use instrukt_connector::{IdentifierFormat, Rule};
use serde_yaml_ng::Value;

use super::_admitted::AdmittedCompany;
use super::_error::{ConfigError, Finding, FindingKind};
use super::_interpolate::{join, key_text};
use super::_layer::read_committed_root_document;
use super::_nats::{NatsTransport, parse_nats_cluster_url};
use super::_schema::KeyFinding;
use super::_secrets::SecretSnapshot;
use crate::home::Home;
use crate::ids::ProjectSlug;
use crate::machine::MachineId;

/// Dotted key of the global conversation route map.
pub const CONVERSATION_ROUTES_KEY: &str = "ingress.conversations";

/// Valid route token length bounds.
const MIN_ROUTE_TOKEN_LEN: usize = 8;
const MAX_ROUTE_TOKEN_LEN: usize = 128;

/// NATS XKey public key length (`X` prefix plus base32 body).
const XKEY_PUBLIC_LEN: usize = 56;

const ROUTE_FIELDS: [&str; 9] = [
    "kind",
    "computer",
    "company",
    "connector",
    "registration",
    "ingress_public_key",
    "destination_public_key",
    "ingress_private_key",
    "destination_private_key",
];

const PAIRING_FIELDS: [&str; 4] = [
    "ingress_public_key",
    "destination_public_key",
    "ingress_private_key",
    "destination_private_key",
];

/// Whether `token` is a safe opaque route path segment within the allowed length bounds.
pub fn is_valid_route_token(token: &str) -> bool {
    (MIN_ROUTE_TOKEN_LEN..=MAX_ROUTE_TOKEN_LEN).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Whether `key` has the exact shape of a NATS XKey public key.
pub fn is_valid_xkey_public(key: &str) -> bool {
    let bytes = key.as_bytes();
    bytes.len() == XKEY_PUBLIC_LEN
        && bytes[0] == b'X'
        && bytes[1..]
            .iter()
            .all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7'))
}

/// Whether `url` is a strictly HTTPS `ingress.url` without credentials, query,
/// or fragment (required whenever `ingress.conversations` is non-empty).
pub fn https_ingress_url_admitted(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
}

/// Whether `text` is a non-blank single-line identifier without control chars.
fn is_valid_identifier(text: &str) -> bool {
    IdentifierFormat::Plain.is_valid(text)
}

/// Reciprocal XKey pairing declared on a remote conversation route
/// (`computer != ingress.computer`). Private fields hold `${NAME}` references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutePairing {
    pub ingress_public_key: String,
    pub destination_public_key: String,
    pub ingress_private_key: String,
    pub destination_private_key: String,
}

/// Delivery mode for a declared conversation route: local to `ingress_computer`
/// or paired remote handoff to another computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationRouteDelivery {
    Local,
    Remote {
        computer: MachineId,
        pairing: RoutePairing,
    },
}

/// Delivery-mode-independent identity of a declared or admitted conversation
/// route, carrying the ingress computer, destination computer, company,
/// connector, and public registration fields without pairing secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationRouteIdentity {
    pub route: String,
    pub kind: String,
    pub ingress_computer: MachineId,
    pub destination_computer: MachineId,
    pub company: ProjectSlug,
    pub connector: ProjectSlug,
    pub registration: BTreeMap<String, String>,
}

impl ConversationRouteIdentity {
    /// Canonical, unambiguous identity string for `(kind, registration)`.
    pub fn canonical_registration(&self) -> String {
        canonical_registration(&self.kind, &self.registration)
    }
}

/// One declared route under global `ingress.conversations.<route>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationRoute {
    pub route: String,
    pub kind: String,
    pub ingress_computer: MachineId,
    pub delivery: ConversationRouteDelivery,
    pub company: ProjectSlug,
    pub connector: ProjectSlug,
    pub registration: BTreeMap<String, String>,
}

impl ConversationRoute {
    /// Destination computer hosting the company home.
    pub fn computer(&self) -> &MachineId {
        match &self.delivery {
            ConversationRouteDelivery::Local => &self.ingress_computer,
            ConversationRouteDelivery::Remote { computer, .. } => computer,
        }
    }

    /// Whether the route hands off to a different computer over the cluster.
    pub fn is_remote(&self) -> bool {
        matches!(self.delivery, ConversationRouteDelivery::Remote { .. })
    }

    /// Reciprocal XKey pairing when this route is remote.
    pub fn pairing(&self) -> Option<&RoutePairing> {
        match &self.delivery {
            ConversationRouteDelivery::Local => None,
            ConversationRouteDelivery::Remote { pairing, .. } => Some(pairing),
        }
    }

    /// Canonical, unambiguous identity string for `(kind, registration)`.
    pub fn canonical_registration(&self) -> String {
        canonical_registration(&self.kind, &self.registration)
    }

    /// Delivery-mode-independent identity of this route.
    pub fn identity(&self) -> ConversationRouteIdentity {
        ConversationRouteIdentity {
            route: self.route.clone(),
            kind: self.kind.clone(),
            ingress_computer: self.ingress_computer.clone(),
            destination_computer: self.computer().clone(),
            company: self.company.clone(),
            connector: self.connector.clone(),
            registration: self.registration.clone(),
        }
    }
}

/// A resolved local-side XKey seed. Implements `PartialEq`/`Eq` so key
/// rotation changes the admitted generation, while redacting its `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedRouteKey(String);

impl ResolvedRouteKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ResolvedRouteKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ResolvedRouteKey(<redacted>)")
    }
}

/// Admitted pairing state for a remote route, carrying only the private key
/// that belongs to this computer (machine `secrets.env` on ingress, company
/// `secrets.env` on destination).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmittedRoutePairing {
    pub ingress_public_key: String,
    pub destination_public_key: String,
    pub ingress_private_key: Option<ResolvedRouteKey>,
    pub destination_private_key: Option<ResolvedRouteKey>,
}

/// Admitted delivery mode for a conversation route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmittedRouteDelivery {
    Local,
    Remote {
        computer: MachineId,
        pairing: AdmittedRoutePairing,
    },
}

/// One admitted conversation route in an [`super::Admitted`] generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmittedConversationRoute {
    pub route: String,
    pub kind: String,
    pub ingress_computer: MachineId,
    pub delivery: AdmittedRouteDelivery,
    pub company: ProjectSlug,
    pub connector: ProjectSlug,
    pub registration: BTreeMap<String, String>,
}

impl AdmittedConversationRoute {
    pub fn computer(&self) -> &MachineId {
        match &self.delivery {
            AdmittedRouteDelivery::Local => &self.ingress_computer,
            AdmittedRouteDelivery::Remote { computer, .. } => computer,
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self.delivery, AdmittedRouteDelivery::Remote { .. })
    }

    pub fn pairing(&self) -> Option<&AdmittedRoutePairing> {
        match &self.delivery {
            AdmittedRouteDelivery::Local => None,
            AdmittedRouteDelivery::Remote { pairing, .. } => Some(pairing),
        }
    }

    pub fn canonical_registration(&self) -> String {
        canonical_registration(&self.kind, &self.registration)
    }

    pub fn identity(&self) -> ConversationRouteIdentity {
        ConversationRouteIdentity {
            route: self.route.clone(),
            kind: self.kind.clone(),
            ingress_computer: self.ingress_computer.clone(),
            destination_computer: self.computer().clone(),
            company: self.company.clone(),
            connector: self.connector.clone(),
            registration: self.registration.clone(),
        }
    }
}

/// Whether `finding` withholds a single conversation route during admission
/// rather than refusing the entire machine layer.
pub fn withholds_conversation_route(finding: &Finding) -> bool {
    finding.kind == FindingKind::ConversationRouteWithheld
        && (finding.key == CONVERSATION_ROUTES_KEY
            || finding
                .key
                .strip_prefix(CONVERSATION_ROUTES_KEY)
                .is_some_and(|rest| rest.starts_with('.')))
}

/// Structural check of `ingress.conversations` run inside `_schema::check`.
pub(super) fn check_structure(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(routes) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of opaque route tokens to conversation route declarations",
        ));
        return;
    };
    let push_kinds = || {
        super::_connectors::declarations()
            .iter()
            .filter(|d| d.transport.is_push())
            .map(|d| d.key)
            .collect::<Vec<_>>()
            .join(", ")
    };
    for (token, entry) in routes {
        let token = key_text(token);
        let at = join(path, &token);
        if !is_valid_route_token(&token) {
            out.push(KeyFinding::new(
                &at,
                FindingKind::InvalidValue,
                "route token must be 8..=128 ASCII letters, digits, `_` or `-`",
            ));
        }
        let Some(fields) = entry.as_mapping() else {
            out.push(KeyFinding::new(
                &at,
                FindingKind::InvalidValue,
                "expected a mapping",
            ));
            continue;
        };
        for (field, _) in fields {
            let name = key_text(field);
            if !ROUTE_FIELDS.contains(&name.as_str()) {
                out.push(KeyFinding::new(
                    &join(&at, &name),
                    FindingKind::UnknownKey,
                    format!(
                        "unknown route field; supported: {}",
                        ROUTE_FIELDS.join(", ")
                    ),
                ));
            }
        }
        let declaration = match fields.get("kind") {
            None => {
                out.push(KeyFinding::new(
                    &join(&at, "kind"),
                    FindingKind::Missing,
                    "missing; name a push connector kind",
                ));
                None
            }
            Some(raw) => match raw.as_str() {
                Some(kind_str) => match super::_connectors::declaration(kind_str) {
                    Some(decl) if decl.transport.is_push() => Some(decl),
                    Some(_) => {
                        out.push(KeyFinding::new(
                            &join(&at, "kind"),
                            FindingKind::InvalidValue,
                            format!(
                                "connector kind `{kind_str}` opens its own outbound connection and uses no inbound conversation route"
                            ),
                        ));
                        None
                    }
                    None => {
                        let supported = push_kinds();
                        let suffix = if supported.is_empty() {
                            "no push connector kinds are installed".to_owned()
                        } else {
                            format!("supported push kinds: {supported}")
                        };
                        out.push(KeyFinding::new(
                            &join(&at, "kind"),
                            FindingKind::InvalidValue,
                            format!("unsupported push connector kind `{kind_str}`; {suffix}"),
                        ));
                        None
                    }
                },
                None => {
                    out.push(KeyFinding::new(
                        &join(&at, "kind"),
                        FindingKind::InvalidValue,
                        "expected a push connector kind name",
                    ));
                    None
                }
            },
        };
        match fields.get("computer") {
            None => out.push(KeyFinding::new(
                &join(&at, "computer"),
                FindingKind::Missing,
                "missing; name the destination computer's stable machine ID",
            )),
            Some(raw) if raw.as_str().and_then(MachineId::parse).is_some() => {}
            Some(_) => out.push(KeyFinding::new(
                &join(&at, "computer"),
                FindingKind::InvalidValue,
                "expected an existing stable machine ID",
            )),
        }
        for (field, label) in [("company", "company slug"), ("connector", "connector name")] {
            match fields.get(field) {
                None => out.push(KeyFinding::new(
                    &join(&at, field),
                    FindingKind::Missing,
                    format!("missing; name the destination {label}"),
                )),
                Some(raw) if raw.as_str().is_some_and(|s| ProjectSlug::parse(s).is_ok()) => {}
                Some(_) => out.push(KeyFinding::new(
                    &join(&at, field),
                    FindingKind::InvalidValue,
                    format!("expected a valid {label} (project slug grammar)"),
                )),
            }
        }
        match fields.get("registration") {
            None => out.push(KeyFinding::new(
                &join(&at, "registration"),
                FindingKind::Missing,
                "missing; declare the connector's exact public registration identifiers",
            )),
            Some(raw) => {
                let reg_path = join(&at, "registration");
                let Some(reg) = raw.as_mapping() else {
                    out.push(KeyFinding::new(
                        &reg_path,
                        FindingKind::InvalidValue,
                        "expected a mapping of registration identifier names to non-blank strings",
                    ));
                    continue;
                };
                if let Some(decl) = declaration {
                    let expected = decl.transport.registration_fields();
                    for required_field in expected {
                        if !reg.contains_key(*required_field) {
                            out.push(KeyFinding::new(
                                &join(&reg_path, required_field),
                                FindingKind::Missing,
                                format!(
                                    "missing required `{}` registration identifier `{required_field}`",
                                    decl.key
                                ),
                            ));
                        }
                    }
                    for (k, v) in reg {
                        let k = key_text(k);
                        let field_path = join(&reg_path, &k);
                        if !expected.contains(&k.as_str()) {
                            out.push(KeyFinding::new(
                                &field_path,
                                FindingKind::UnknownKey,
                                format!(
                                    "unknown registration field for `{}`; expected: {}",
                                    decl.key,
                                    expected.join(", ")
                                ),
                            ));
                        } else {
                            let format = decl
                                .fields
                                .iter()
                                .find(|f| f.name == k)
                                .and_then(|f| match f.rule {
                                    Rule::Identifier { format, .. } => Some(format),
                                    _ => None,
                                })
                                .unwrap_or(IdentifierFormat::Plain);
                            if !v.as_str().is_some_and(|s| format.is_valid(s)) {
                                out.push(KeyFinding::new(
                                    &field_path,
                                    FindingKind::InvalidValue,
                                    format!("expected {}", format.expected_description()),
                                ));
                            }
                        }
                    }
                } else {
                    for (k, v) in reg {
                        let k = key_text(k);
                        if !v.as_str().is_some_and(is_valid_identifier) {
                            out.push(KeyFinding::new(
                                &join(&reg_path, &k),
                                FindingKind::InvalidValue,
                                "expected a non-blank single-line identifier",
                            ));
                        }
                    }
                }
            }
        }
        for pub_field in ["ingress_public_key", "destination_public_key"] {
            if let Some(raw) = fields.get(pub_field)
                && !raw.as_str().is_some_and(is_valid_xkey_public)
            {
                out.push(KeyFinding::new(
                    &join(&at, pub_field),
                    FindingKind::InvalidValue,
                    "expected a NATS XKey public key (`X` followed by 55 base32 characters)",
                ));
            }
        }
        if let (Some(ingress_pub), Some(dest_pub)) = (
            fields.get("ingress_public_key").and_then(Value::as_str),
            fields.get("destination_public_key").and_then(Value::as_str),
        ) && is_valid_xkey_public(ingress_pub)
            && is_valid_xkey_public(dest_pub)
            && ingress_pub == dest_pub
        {
            out.push(KeyFinding::new(
                &join(&at, "destination_public_key"),
                FindingKind::InvalidValue,
                "destination_public_key must be distinct from ingress_public_key",
            ));
        }
        for priv_field in ["ingress_private_key", "destination_private_key"] {
            if let Some(raw) = fields.get(priv_field)
                && !raw.as_str().is_some_and(super::is_secret_reference)
            {
                out.push(KeyFinding::new(
                    &join(&at, priv_field),
                    FindingKind::InvalidValue,
                    "expected an exact ${NAME} secret reference; literal private keys are forbidden",
                ));
            }
        }
    }
}

/// Global cross-key rules for `ingress.conversations`: HTTPS `ingress.url`,
/// `ingress.computer`/`ingress.port`, remote pairing completeness, TLS-first
/// cluster transport, and uniqueness of registrations and destinations.
pub(super) fn check_cross_keys(global: &Value, out: &mut Vec<KeyFinding>) {
    let Some(ingress) = global.get("ingress") else {
        return;
    };
    let Some(routes) = ingress.get("conversations").and_then(Value::as_mapping) else {
        return;
    };
    if routes.is_empty() {
        return;
    }
    let ingress_computer = ingress
        .get("computer")
        .and_then(Value::as_str)
        .and_then(MachineId::parse);
    if ingress_computer.is_none() {
        out.push(KeyFinding::new(
            CONVERSATION_ROUTES_KEY,
            FindingKind::Missing,
            "conversation routes require ingress.computer to name the ingress machine",
        ));
    }
    if ingress
        .get("port")
        .and_then(Value::as_u64)
        .is_none_or(|p| !(1..=65535).contains(&p))
    {
        out.push(KeyFinding::new(
            CONVERSATION_ROUTES_KEY,
            FindingKind::Missing,
            "conversation routes require ingress.port (1..65535)",
        ));
    }
    match ingress.get("url").and_then(Value::as_str) {
        None => out.push(KeyFinding::new(
            "ingress.url",
            FindingKind::Missing,
            "conversation routes require an https ingress.url",
        )),
        Some(url) if !https_ingress_url_admitted(url) => out.push(KeyFinding::new(
            "ingress.url",
            FindingKind::InvalidValue,
            "conversation routes require an absolute https ingress.url without credentials, query, or fragment",
        )),
        Some(_) => {}
    }

    let cluster_transport = global
        .get(super::NATS_KEY)
        .and_then(|n| n.get("cluster"))
        .and_then(|c| c.get("url"))
        .and_then(Value::as_str)
        .and_then(parse_nats_cluster_url);

    let mut seen_registrations: BTreeMap<String, String> = BTreeMap::new();
    let mut seen_destinations: BTreeMap<(String, String, String), String> = BTreeMap::new();
    let mut any_remote = false;

    for (token, entry) in routes {
        let token = key_text(token);
        let at = join(CONVERSATION_ROUTES_KEY, &token);
        let Some(fields) = entry.as_mapping() else {
            continue;
        };
        let route_computer = fields
            .get("computer")
            .and_then(Value::as_str)
            .and_then(MachineId::parse);
        if let (Some(ingress_id), Some(dest_id)) = (&ingress_computer, &route_computer) {
            let is_remote = dest_id != ingress_id;
            if is_remote {
                any_remote = true;
                for field in PAIRING_FIELDS {
                    if !fields.contains_key(field) {
                        out.push(KeyFinding::new(
                            &join(&at, field),
                            FindingKind::Missing,
                            "remote conversation routes require complete reciprocal XKey pairing (ingress_public_key, destination_public_key, ingress_private_key, destination_private_key)",
                        ));
                    }
                }
            } else {
                for field in PAIRING_FIELDS {
                    if fields.contains_key(field) {
                        out.push(KeyFinding::new(
                            &join(&at, field),
                            FindingKind::InvalidValue,
                            "local conversation routes (computer == ingress.computer) do not use remote XKey pairing fields",
                        ));
                    }
                }
            }
        }
        if let (Some(kind), Some(reg_map)) = (
            fields.get("kind").and_then(Value::as_str),
            fields.get("registration").and_then(Value::as_mapping),
        ) {
            let mut reg = BTreeMap::new();
            let mut all_valid = true;
            for (k, v) in reg_map {
                if let Some(text) = v.as_str().filter(|s| is_valid_identifier(s)) {
                    reg.insert(key_text(k), text.to_owned());
                } else {
                    all_valid = false;
                }
            }
            if all_valid && !reg.is_empty() {
                let canon = canonical_registration(kind, &reg);
                if let Some(other) = seen_registrations.get(&canon) {
                    out.push(KeyFinding::new(
                        &at,
                        FindingKind::InvalidValue,
                        format!(
                            "registration duplicates route `{other}`; each provider registration maps to at most one route"
                        ),
                    ));
                } else {
                    seen_registrations.insert(canon, token.clone());
                }
            }
        }
        if let (Some(computer), Some(company), Some(connector)) = (
            fields.get("computer").and_then(Value::as_str),
            fields.get("company").and_then(Value::as_str),
            fields.get("connector").and_then(Value::as_str),
        ) {
            let dest_key = (
                computer.to_owned(),
                company.to_owned(),
                connector.to_owned(),
            );
            if let Some(other) = seen_destinations.get(&dest_key) {
                out.push(KeyFinding::new(
                    &at,
                    FindingKind::InvalidValue,
                    format!(
                        "destination ({computer}, {company}, {connector}) duplicates route `{other}`; each connector has at most one route"
                    ),
                ));
            } else {
                seen_destinations.insert(dest_key, token);
            }
        }
    }

    if any_remote && cluster_transport != Some(NatsTransport::TlsFirst) {
        let (kind, message) = match cluster_transport {
            None => (
                FindingKind::Missing,
                "remote conversation routes require an explicit TLS-first nats.cluster.url (`tls://<host>:<port>`)",
            ),
            Some(NatsTransport::Plain) => (
                FindingKind::InvalidValue,
                "remote conversation routes require explicit TLS-first `tls://<host>:<port>` for nats.cluster.url; plaintext `nats://` is refused",
            ),
            Some(NatsTransport::TlsFirst) => unreachable!(),
        };
        out.push(KeyFinding::new("nats.cluster.url", kind, message));
    }
}

/// Parses structurally valid `ingress.conversations` routes from the global
/// layer value, rejecting malformed declarations.
pub(super) fn parse(global: &Value) -> Result<BTreeMap<String, ConversationRoute>, ConfigError> {
    let Some(ingress) = global.get("ingress") else {
        return Ok(BTreeMap::new());
    };
    let Some(raw_routes) = ingress.get("conversations").filter(|v| !v.is_null()) else {
        return Ok(BTreeMap::new());
    };
    let mut findings = Vec::new();
    check_structure(raw_routes, CONVERSATION_ROUTES_KEY, &mut findings);
    check_cross_keys(global, &mut findings);
    if let Some(first) = findings.first() {
        return Err(ConfigError::InvalidValue {
            key: first.key.clone(),
            message: first.message.clone(),
        });
    }
    let Some(routes_map) = raw_routes.as_mapping().filter(|m| !m.is_empty()) else {
        return Ok(BTreeMap::new());
    };
    let ingress_computer = ingress
        .get("computer")
        .and_then(Value::as_str)
        .and_then(MachineId::parse)
        .ok_or_else(|| ConfigError::InvalidValue {
            key: "ingress.computer".into(),
            message: "conversation routes require ingress.computer".into(),
        })?;
    let mut parsed = BTreeMap::new();
    for (token, entry) in routes_map {
        let route_token = key_text(token);
        let Some(fields) = entry.as_mapping() else {
            continue;
        };
        let str_field = |name: &str| {
            fields
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let slug_field = |name: &str| -> Result<ProjectSlug, ConfigError> {
            let key = join(CONVERSATION_ROUTES_KEY, &join(&route_token, name));
            let raw = fields.get(name).and_then(Value::as_str).ok_or_else(|| {
                ConfigError::InvalidValue {
                    key: key.clone(),
                    message: format!("missing {name}"),
                }
            })?;
            ProjectSlug::parse(raw).map_err(|e| ConfigError::InvalidValue {
                key,
                message: e.to_string(),
            })
        };
        let computer = fields
            .get("computer")
            .and_then(Value::as_str)
            .and_then(MachineId::parse)
            .ok_or_else(|| ConfigError::InvalidValue {
                key: join(CONVERSATION_ROUTES_KEY, &join(&route_token, "computer")),
                message: "invalid machine ID".into(),
            })?;
        let registration = fields
            .get("registration")
            .and_then(Value::as_mapping)
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| v.as_str().map(|text| (key_text(k), text.to_owned())))
            .collect();
        let delivery = if computer != ingress_computer {
            ConversationRouteDelivery::Remote {
                computer,
                pairing: RoutePairing {
                    ingress_public_key: str_field("ingress_public_key"),
                    destination_public_key: str_field("destination_public_key"),
                    ingress_private_key: str_field("ingress_private_key"),
                    destination_private_key: str_field("destination_private_key"),
                },
            }
        } else {
            ConversationRouteDelivery::Local
        };
        let company = slug_field("company")?;
        let connector = slug_field("connector")?;
        let kind = str_field("kind");
        parsed.insert(
            route_token.clone(),
            ConversationRoute {
                route: route_token,
                kind,
                ingress_computer: ingress_computer.clone(),
                delivery,
                company,
                connector,
                registration,
            },
        );
    }
    Ok(parsed)
}

/// Validates local-machine bindings for each structurally valid conversation
/// route:
/// - on the ingress computer (remote routes): resolves `ingress_private_key`
///   from machine `secrets.env` without requiring a remote company checkout;
/// - on the destination computer (local or remote): verifies the committed
///   company declaration (`company.yaml`) matches `(connector, kind,
///   registration)` exactly, and for remote routes resolves
///   `destination_private_key` from that company's `secrets.env`.
///
/// Any route failing local binding or secret resolution is withheld with a
/// [`FindingKind::ConversationRouteWithheld`] finding, leaving unrelated
/// routes and unrelated connectors admitted.
pub(super) fn admit_local_bindings(
    home: &Home,
    global: &Value,
    this: Option<&MachineId>,
    companies: Option<&[AdmittedCompany]>,
    machine_secrets: Option<&SecretSnapshot>,
) -> (BTreeMap<String, AdmittedConversationRoute>, Vec<KeyFinding>) {
    let Ok(routes) = parse(global) else {
        return (BTreeMap::new(), Vec::new());
    };
    if routes.is_empty() {
        return (BTreeMap::new(), Vec::new());
    }
    let mut admitted = BTreeMap::new();
    let mut findings = Vec::new();
    let mut loaded_machine_secrets: Option<SecretSnapshot> = None;

    for (token, route) in routes {
        let at = join(CONVERSATION_ROUTES_KEY, &token);
        let on_ingress = this.is_some_and(|id| id == &route.ingress_computer);
        let on_destination = this.is_some_and(|id| id == route.computer());

        let mut ingress_private_key = None;
        let mut destination_private_key = None;
        let mut withheld = false;

        if on_ingress && let Some(pairing) = route.pairing() {
            let snapshot = match machine_secrets {
                Some(snapshot) => snapshot,
                None => loaded_machine_secrets.get_or_insert_with(|| {
                    SecretSnapshot::read(home, &super::SecretSource::Machine)
                }),
            };
            match snapshot.resolve(&pairing.ingress_private_key) {
                Ok(secret) => ingress_private_key = Some(ResolvedRouteKey(secret)),
                Err(error) => {
                    findings.push(KeyFinding::new(
                        &join(&at, "ingress_private_key"),
                        FindingKind::ConversationRouteWithheld,
                        format!(
                            "conversation route `{token}` withheld: {error}; set it with `instrukt secrets set <NAME>`"
                        ),
                    ));
                    withheld = true;
                }
            }
        }

        if on_destination {
            match check_committed_company_registration(home, &route, companies) {
                Ok(()) => {}
                Err(reason) => {
                    findings.push(KeyFinding::new(
                        &at,
                        FindingKind::ConversationRouteWithheld,
                        format!("conversation route `{token}` withheld: {reason}"),
                    ));
                    withheld = true;
                }
            }
            if let Some(pairing) = route.pairing() {
                let company_secrets = SecretSnapshot::read(
                    home,
                    &super::SecretSource::Company(route.company.clone()),
                );
                match company_secrets.resolve(&pairing.destination_private_key) {
                    Ok(secret) => destination_private_key = Some(ResolvedRouteKey(secret)),
                    Err(error) => {
                        findings.push(KeyFinding::new(
                            &join(&at, "destination_private_key"),
                            FindingKind::ConversationRouteWithheld,
                            format!(
                                "conversation route `{token}` withheld: {error}; set it with `instrukt secrets set <NAME> --company {}`",
                                route.company
                            ),
                        ));
                        withheld = true;
                    }
                }
            }
        }

        if !withheld {
            let delivery = match route.delivery {
                ConversationRouteDelivery::Local => AdmittedRouteDelivery::Local,
                ConversationRouteDelivery::Remote { computer, pairing } => {
                    AdmittedRouteDelivery::Remote {
                        computer,
                        pairing: AdmittedRoutePairing {
                            ingress_public_key: pairing.ingress_public_key,
                            destination_public_key: pairing.destination_public_key,
                            ingress_private_key,
                            destination_private_key,
                        },
                    }
                }
            };
            admitted.insert(
                token,
                AdmittedConversationRoute {
                    route: route.route,
                    kind: route.kind,
                    ingress_computer: route.ingress_computer,
                    delivery,
                    company: route.company,
                    connector: route.connector,
                    registration: route.registration,
                },
            );
        }
    }

    (admitted, findings)
}

/// Verifies the destination company's committed `company.yaml` declares
/// `route.connector` with kind `route.kind` and exact matching `registration`.
fn check_committed_company_registration(
    home: &Home,
    route: &ConversationRoute,
    admitted_companies: Option<&[AdmittedCompany]>,
) -> Result<(), String> {
    let entry: Value = if let Some(companies) = admitted_companies {
        let company = companies
            .iter()
            .find(|c| c.name == route.company)
            .ok_or_else(|| {
                format!(
                    "destination company `{}` is not admitted on this computer",
                    route.company
                )
            })?;
        let connector = company
            .connectors
            .iter()
            .find(|c| c.key == route.connector.as_str())
            .ok_or_else(|| {
                format!(
                    "company `{}` committed declaration has no connector `{}`",
                    route.company, route.connector
                )
            })?;
        if connector.kind != route.kind {
            return Err(format!(
                "company `{}` connector `{}` declares kind `{}`, not `{}`",
                route.company, route.connector, connector.kind, route.kind
            ));
        }
        connector.entry.clone()
    } else {
        let dir = home.company_dir(&route.company);
        let doc = read_committed_root_document(&dir, super::COMPANY_DOCUMENT)
            .map_err(|error| {
                format!(
                    "company `{}` committed declaration cannot be read: {error}",
                    route.company
                )
            })?
            .ok_or_else(|| {
                format!(
                    "company `{}` has no committed `{}` on this computer",
                    route.company,
                    super::COMPANY_DOCUMENT
                )
            })?;
        let connectors = doc
            .value
            .get("connectors")
            .and_then(Value::as_mapping)
            .ok_or_else(|| {
                format!(
                    "company `{}` committed declaration declares no connectors",
                    route.company
                )
            })?;
        let raw_entry = connectors.get(route.connector.as_str()).ok_or_else(|| {
            format!(
                "company `{}` committed declaration has no connector `{}`",
                route.company, route.connector
            )
        })?;
        let declared_kind = raw_entry
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or(route.connector.as_str());
        if declared_kind != route.kind {
            return Err(format!(
                "company `{}` connector `{}` declares kind `{declared_kind}`, not `{}`",
                route.company, route.connector, route.kind
            ));
        }
        raw_entry.clone()
    };

    for (field, expected) in &route.registration {
        let actual = entry.get(field.as_str()).and_then(Value::as_str);
        if actual != Some(expected.as_str()) {
            return Err(format!(
                "company `{}` connector `{}` registration `{field}` does not match route registration",
                route.company, route.connector
            ));
        }
    }
    Ok(())
}

/// Redacts any literal secrets accidentally placed in `ingress_private_key` or
/// `destination_private_key` on read, preserving valid `${NAME}` references.
pub(super) fn redact(value: &mut Value) {
    let Some(routes) = value
        .get_mut("ingress")
        .and_then(|ingress| ingress.get_mut("conversations"))
        .and_then(Value::as_mapping_mut)
    else {
        return;
    };
    for route in routes.values_mut() {
        if let Some(fields) = route.as_mapping_mut() {
            for field in ["ingress_private_key", "destination_private_key"] {
                if let Some(raw) = fields.get_mut(field)
                    && !raw.as_str().is_some_and(super::is_secret_reference)
                {
                    *raw = Value::String("[redacted]".into());
                }
            }
        }
    }
}

/// The routes whose definitions did not change between `before` and `next`
/// global documents (used by `patch` so unrelated global edits are not blocked
/// by a pre-existing committed-company withdrawal on another route).
pub(super) fn unchanged_routes(before: &Value, next: &Value) -> BTreeSet<String> {
    let Some(before_map) = before
        .get("ingress")
        .and_then(|i| i.get("conversations"))
        .and_then(Value::as_mapping)
    else {
        return BTreeSet::new();
    };
    let Some(next_map) = next
        .get("ingress")
        .and_then(|i| i.get("conversations"))
        .and_then(Value::as_mapping)
    else {
        return BTreeSet::new();
    };
    let mut unchanged = BTreeSet::new();
    for (k, before_val) in before_map {
        if next_map.get(k) == Some(before_val) {
            unchanged.insert(key_text(k));
        }
    }
    unchanged
}

/// Route token extracted from a finding key `ingress.conversations.<token>`
/// (or `ingress.conversations.<token>.<field>`).
pub(super) fn route_token_from_key(key: &str) -> Option<&str> {
    let rest = key
        .strip_prefix(CONVERSATION_ROUTES_KEY)?
        .strip_prefix('.')?;
    let token = rest.split('.').next()?;
    (!token.is_empty()).then_some(token)
}

/// Editor JSON Schema for global `ingress.conversations`.
pub(super) fn editor_schema() -> serde_json::Value {
    use super::_schema::secret_reference;
    use serde_json::json;

    let push_kinds: Vec<&str> = super::_connectors::declarations()
        .iter()
        .filter(|d| d.transport.is_push())
        .map(|d| d.key)
        .collect();
    let kind_schema = if push_kinds.is_empty() {
        json!({
            "type": "string",
            "description": "Registered push connector kind name.",
        })
    } else {
        json!({
            "enum": push_kinds,
            "description": "Registered push connector kind name.",
        })
    };

    json!({
        "type": "object",
        "description": "Inbound push-connector routes keyed by an opaque route token served at `POST /hooks/inbound/conversations/<route>`. Requires `ingress.computer`, `ingress.port`, and an `https://` `ingress.url`. Remote routes (`computer != ingress.computer`) additionally require explicit `tls://` `nats.cluster.url` and reciprocal XKey pairing.",
        "propertyNames": {
            "type": "string",
            "pattern": "^[A-Za-z0-9_-]{8,128}$",
        },
        "additionalProperties": {
            "type": "object",
            "additionalProperties": false,
            "required": ["kind", "computer", "company", "connector", "registration"],
            "properties": {
                "kind": kind_schema,
                "computer": {
                    "type": "string",
                    "pattern": "^[0-9a-f]{16,64}$",
                    "description": "Stable machine ID of the destination computer hosting the company home.",
                },
                "company": {
                    "type": "string",
                    "pattern": "^[a-z0-9][a-z0-9._-]*$",
                    "description": "Destination company slug.",
                },
                "connector": {
                    "type": "string",
                    "pattern": "^[a-z0-9][a-z0-9._-]*$",
                    "description": "Destination connector key declared in the company home.",
                },
                "registration": {
                    "type": "object",
                    "description": "Public provider registration identifiers matching the destination connector's committed declaration.",
                    "additionalProperties": {
                        "type": "string",
                        "pattern": "^[^\\n\\r]*\\S[^\\n\\r]*$",
                    },
                },
                "ingress_public_key": {
                    "type": "string",
                    "pattern": "^X[A-Z2-7]{55}$",
                    "description": "Pinned NATS XKey public key of the ingress computer (remote routes only; distinct from `destination_public_key`).",
                },
                "destination_public_key": {
                    "type": "string",
                    "pattern": "^X[A-Z2-7]{55}$",
                    "description": "Pinned NATS XKey public key of the destination computer (remote routes only; distinct from `ingress_public_key`).",
                },
                "ingress_private_key": secret_reference(
                    "NATS XKey private seed on the ingress computer (remote routes only; resolved only on the ingress computer)",
                    super::LayerKind::Global,
                ),
                "destination_private_key": secret_reference(
                    "NATS XKey private seed on the destination computer (remote routes only; resolved only from the destination company's secrets file)",
                    super::LayerKind::Company,
                ),
            },
        },
    })
}
