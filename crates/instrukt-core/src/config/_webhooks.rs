//! Raw project and company source declarations and their homes' signing
//! material. No environment fallback.

use crate::home::Home;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;

use super::ConfigError;
use crate::machine::MachineId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebhookProtocol {
    Native,
    Github,
    #[serde(rename = "hmac-sha256")]
    HmacSha256,
}

impl WebhookProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Github => "github",
            Self::HmacSha256 => "hmac-sha256",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookSource {
    secret: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    state: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subject_from: Option<String>,
    #[serde(default = "native", skip_serializing_if = "is_native")]
    verify: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_secret: Option<String>,
}

pub type WebhookSources = BTreeMap<String, WebhookSource>;

fn native() -> String {
    "native".into()
}

fn is_native(value: &str) -> bool {
    value == "native"
}

/// One event-domain segment, shared by declarations and HTTP routing.
pub fn webhook_domain(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// An event name consists of one or more nonempty domain-shaped segments.
pub fn webhook_name(text: &str) -> bool {
    text.split('.').all(webhook_domain)
}

/// Expanded values never implement Debug or Serialize.
pub struct SigningSecrets {
    pub current: String,
    pub previous: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ingress {
    pub computer: MachineId,
    pub port: u16,
    /// The computer that reacts to external facts, when another than the
    /// ingress.
    #[serde(default)]
    pub reactions: Option<MachineId>,
    /// The public https address (or loopback http address for local testing)
    /// at which the operator's edge forwards the receiver's inbound paths.
    #[serde(default)]
    pub url: Option<String>,
}

/// Whether `url` is a valid `ingress.url`: an absolute `https` address (or
/// loopback `http` address) without credentials, query, or fragment.
pub fn ingress_url_admitted(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return false;
    };
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return false;
    }
    super::_mcp::admitted_address(parsed.as_str())
}

impl Ingress {
    /// The one computer that activates procedures for external facts.
    pub fn reacting(&self) -> &MachineId {
        self.reactions.as_ref().unwrap_or(&self.computer)
    }
}

/// The computer that reacts to external facts as `raw`, a global layer's
/// `ingress` value, names it: `ingress.reactions`, or else
/// `ingress.computer`; `None` when it names neither.
pub(super) fn reacting(raw: Option<&Value>) -> Option<MachineId> {
    let raw = raw?;
    ["reactions", "computer"].into_iter().find_map(|key| {
        raw.get(key)
            .and_then(Value::as_str)
            .and_then(MachineId::parse)
    })
}

fn invalid(key: &str, message: &str) -> ConfigError {
    ConfigError::InvalidValue {
        key: key.into(),
        message: message.into(),
    }
}

fn reference(text: &str) -> Option<&str> {
    let name = text.strip_prefix("${")?.strip_suffix('}')?;
    let mut bytes = name.bytes();
    if !bytes
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        || !bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return None;
    }
    Some(name)
}

pub(super) fn parse(raw: Option<&Value>) -> Result<WebhookSources, ConfigError> {
    let Some(raw) = raw else {
        return Ok(BTreeMap::new());
    };
    // Do not include serde's error: a malformed declaration may contain literal material.
    let sources: WebhookSources = serde_yaml_ng::from_value(raw.clone()).map_err(|_| invalid("webhooks", "expected domain-keyed source maps with required secret and optional previous_secret, verify, header, name_from or name"))?;
    if raw.as_mapping().is_some_and(|sources| {
        sources.values().any(|source| {
            [
                "previous_secret",
                "header",
                "name",
                "name_from",
                "subject_from",
            ]
            .iter()
            .any(|field| source.get(*field).is_some_and(Value::is_null))
        })
    }) {
        return Err(invalid(
            "webhooks",
            "declared optional source fields cannot be null",
        ));
    }
    for (domain, source) in &sources {
        let key = format!("webhooks.{domain}");
        if !webhook_domain(domain) {
            return Err(invalid(
                "webhooks",
                "source domains must match [a-z][a-z0-9_]*",
            ));
        }
        if source
            .subject_from
            .as_deref()
            .is_some_and(|field| field.is_empty() || field.split('.').any(str::is_empty))
            || source.state.iter().any(|name| !webhook_name(name))
            || (!source.state.is_empty()
                && source
                    .subject_from
                    .as_deref()
                    .is_none_or(|field| field.is_empty() || field.split('.').any(str::is_empty)))
        {
            return Err(invalid(
                &key,
                "state names require a nonempty dotted subject_from payload field",
            ));
        }
        let protocol = source.protocol()?;
        if source.name.is_some() && source.name_from.is_some()
            || protocol == WebhookProtocol::Github
                && (source.name.is_some() || source.name_from.is_some())
        {
            return Err(invalid(
                &key,
                "choose exactly one name source: native body, name_from, name or verify: github",
            ));
        }
        if source
            .name
            .as_deref()
            .is_some_and(|name| !webhook_name(name))
            || source.name_from.as_deref().is_some_and(str::is_empty)
        {
            return Err(invalid(
                &key,
                "name must match the event-name grammar; name_from must be a nonempty top-level field",
            ));
        }
        let header_valid = source.header.as_deref().is_some_and(|header| {
            !header.is_empty()
                && header
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        });
        if protocol == WebhookProtocol::HmacSha256 && !header_valid
            || protocol != WebhookProtocol::HmacSha256 && source.header.is_some()
        {
            return Err(invalid(
                &key,
                "hmac-sha256 requires a valid HTTP header name; native and github use their built-in headers",
            ));
        }
        for (field, text) in [
            ("secret", Some(&source.secret)),
            ("previous_secret", source.previous_secret.as_ref()),
        ] {
            if text.is_some_and(|text| reference(text).is_none()) {
                return Err(invalid(
                    &format!("webhooks.{domain}.{field}"),
                    "expected an exact ${NAME} reference; literal signing material is forbidden",
                ));
            }
        }
    }
    Ok(sources)
}

pub(super) fn ingress(raw: Option<&Value>) -> Result<Ingress, ConfigError> {
    let ingress: Ingress =
        serde_yaml_ng::from_value(raw.cloned().unwrap_or_default()).map_err(|_| {
            invalid(
                "ingress",
                "requires stable computer ID and TCP port (1..65535)",
            )
        })?;
    if ingress.port == 0 {
        return Err(invalid("ingress.port", "must be nonzero"));
    }
    if let Some(ref url) = ingress.url
        && !ingress_url_admitted(url)
    {
        return Err(invalid(
            "ingress.url",
            "expected an absolute https URL (or loopback http URL) with no credentials, query, or fragment",
        ));
    }
    Ok(ingress)
}

impl WebhookSource {
    pub fn protocol(&self) -> Result<WebhookProtocol, ConfigError> {
        match self.verify.as_str() {
            "native" => Ok(WebhookProtocol::Native),
            "github" => Ok(WebhookProtocol::Github),
            "hmac-sha256" => Ok(WebhookProtocol::HmacSha256),
            value
                if !value.is_empty()
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') =>
            {
                Err(invalid(
                    "webhooks.verify",
                    &format!("unknown verification scheme {value}"),
                ))
            }
            _ => Err(invalid(
                "webhooks.verify",
                "unknown verification scheme (expected native, github or hmac-sha256)",
            )),
        }
    }

    pub fn signature_header(&self) -> &str {
        match self.verify.as_str() {
            "github" => "X-Hub-Signature-256",
            "hmac-sha256" => self.header.as_deref().unwrap_or_default(),
            _ => "X-Hook-Signature",
        }
    }

    pub fn name_from(&self) -> Option<&str> {
        self.name_from.as_deref()
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The signing values, resolved from the declaring home's protected
    /// file alone: the machine's for a project source, the company home's
    /// own for a company source.
    pub fn resolve(
        &self,
        home: &Home,
        secrets: &super::SecretSource,
    ) -> Result<SigningSecrets, ConfigError> {
        Ok(SigningSecrets {
            current: super::resolve_secret_from(home, secrets, &self.secret)?,
            previous: self
                .previous_secret
                .as_deref()
                .map(|r| super::resolve_secret_from(home, secrets, r))
                .transpose()?,
        })
    }
}

/// The editor schema of `layer`'s `webhooks`, a project layer's or a company
/// home's: the two differ only in the home a source's endpoint and its
/// signing references belong to.
pub(super) fn editor_schema(layer: super::LayerKind) -> serde_json::Value {
    use super::_schema::secret_reference;
    use serde_json::json;
    let endpoint = match layer {
        super::LayerKind::Company => "/hooks/inbound/company/<name>/<domain>",
        super::LayerKind::Global | super::LayerKind::Project => {
            "/hooks/inbound/project/<slug>/<domain>"
        }
    };
    let source = json!({
        "type": "object", "additionalProperties": false, "required": ["secret"],
        "description": "One event source, under its event domain: how its deliveries are \
            verified and where each one's event name comes from.",
        "properties": {
            "secret": secret_reference(
                "The signing secret every delivery is verified against",
                layer,
            ),
            "previous_secret": secret_reference(
                "The signing secret being rotated out, which verifies too until it is removed",
                layer,
            ),
            "verify": {
                "enum": ["native", "github", "hmac-sha256"], "default": "native",
                "description": "The verification scheme: `native` (`X-Hook-Signature`), `github` \
                    (`X-Hub-Signature-256` and GitHub's normalizer) or `hmac-sha256` (the \
                    declared `header`); never an unsigned fallback.",
            },
            "header": {
                "type": "string", "pattern": "^[!#$%&'*+.^_`|~0-9A-Za-z-]+$",
                "description": "The HTTP header carrying the signature; required with \
                    `verify: hmac-sha256` and refused with the other schemes.",
            },
            "state": {
                "type":"array",
                "items":{"type":"string","pattern":"^[a-z][a-z0-9_]*(\\.[a-z][a-z0-9_]*)*$"},
                "description": "Event names, without the domain, that are external state \
                    rather than occurrences; requires `subject_from`.",
            },
            "subject_from": {
                "type":"string","minLength":1,
                "description": "The dotted payload field whose nonempty string or number \
                    qualifies the source's subject for its state names.",
            },
            "name_from": {
                "type": "string", "minLength": 1,
                "description": "The top-level JSON field whose string value names each \
                    delivery's event, normalized to the event-name grammar; exclusive with \
                    `name` and with `verify: github`.",
            },
            "name": {
                "type": "string", "pattern": "^[a-z][a-z0-9_]*(\\.[a-z][a-z0-9_]*)*$",
                "description": "A fixed event name for every delivery; exclusive with \
                    `name_from` and with `verify: github`.",
            }
        },
        "allOf": [
            {"if":{"required":["state"],"properties":{"state":{"minItems":1}}},"then":{"required":["subject_from"]}},
            {"not": {"required": ["name", "name_from"]}},
            {"if": {"required": ["verify"], "properties": {"verify": {"const": "github"}}},
             "then": {"not": {"anyOf": [{"required": ["name"]}, {"required": ["name_from"]}]}}},
            {"if": {"required": ["verify"], "properties": {"verify": {"const": "hmac-sha256"}}},
             "then": {"required": ["header"]}, "else": {"not": {"required": ["header"]}}}
        ]
    });
    json!({
        "type": "object",
        "description": format!(
            "Inbound event sources, keyed by event domain (`[a-z][a-z0-9_]*`); each declared \
             domain is served at `{endpoint}`, and a delivery's event type is \
             `<domain>.<name>`."
        ),
        "propertyNames": {"pattern": "^[a-z][a-z0-9_]*$"},
        "additionalProperties": source,
    })
}

pub(super) fn redact(value: &mut Value) {
    let Some(sources) = value.get_mut("webhooks").and_then(Value::as_mapping_mut) else {
        return;
    };
    for source in sources.values_mut() {
        if let Some(fields) = source.as_mapping_mut() {
            for field in ["secret", "previous_secret"] {
                if let Some(value) = fields.get_mut(field)
                    && !value.as_str().is_some_and(|text| reference(text).is_some())
                {
                    *value = Value::String("[redacted]".into());
                }
            }
        }
    }
}

impl WebhookSource {
    pub fn delivery_kind(&self, name: &str) -> crate::event_type::DeliveryKind {
        if self.state.iter().any(|n| n == name) {
            crate::event_type::DeliveryKind::State
        } else {
            crate::event_type::DeliveryKind::Occurrence
        }
    }
    pub fn subject_from(&self) -> Option<&str> {
        self.subject_from.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfigError, parse};

    fn refuses(declaration: &str, key: &str, message: &str) {
        let raw = serde_yaml_ng::from_str(declaration).unwrap();
        match parse(Some(&raw)).unwrap_err() {
            ConfigError::InvalidValue {
                key: actual_key,
                message: actual_message,
            } => {
                assert_eq!(actual_key, key);
                assert_eq!(actual_message, message);
            }
            error => panic!("unexpected finding: {error}"),
        }
    }

    #[test]
    fn external_mappings_are_refused_with_a_safe_generic_finding() {
        for declaration in [
            "{erp: {home: person, secret: '${HOOK_KEY}'}}",
            "{erp: literal-signing-material}",
        ] {
            refuses(
                declaration,
                "webhooks",
                "expected domain-keyed source maps with required secret and optional previous_secret, verify, header, name_from or name",
            );
        }
    }

    #[test]
    fn github_names_cannot_be_overridden() {
        refuses(
            "{github: {verify: github, secret: '${HOOK_KEY}', name: push}}",
            "webhooks.github",
            "choose exactly one name source: native body, name_from, name or verify: github",
        );
    }

    #[test]
    fn a_declared_previous_reference_cannot_be_null() {
        refuses(
            "{erp: {secret: '${HOOK_KEY}', previous_secret: null}}",
            "webhooks",
            "declared optional source fields cannot be null",
        );
    }

    #[test]
    fn conflicting_name_sources_are_findings() {
        refuses(
            "{erp: {secret: '${HOOK_KEY}', name: paid, name_from: type}}",
            "webhooks.erp",
            "choose exactly one name source: native body, name_from, name or verify: github",
        );
    }

    #[test]
    fn generic_hmac_requires_a_signature_header() {
        refuses(
            "{erp: {verify: hmac-sha256, secret: '${HOOK_KEY}'}}",
            "webhooks.erp",
            "hmac-sha256 requires a valid HTTP header name; native and github use their built-in headers",
        );
    }

    #[test]
    fn fixed_names_must_match_the_name_grammar() {
        refuses(
            "{erp: {secret: '${HOOK_KEY}', name: invoice..paid}}",
            "webhooks.erp",
            "name must match the event-name grammar; name_from must be a nonempty top-level field",
        );
    }

    #[test]
    fn declared_domains_must_be_single_valid_segments() {
        refuses(
            "{er.p: {secret: '${HOOK_KEY}'}}",
            "webhooks",
            "source domains must match [a-z][a-z0-9_]*",
        );
    }

    #[test]
    fn unknown_verification_schemes_are_named_findings() {
        refuses(
            "{billing: {verify: stripe, secret: '${HOOK_KEY}', name_from: type}}",
            "webhooks.verify",
            "unknown verification scheme stripe",
        );
    }
}
