//! Raw project and company source declarations and their homes' signing
//! material. No environment fallback.

use crate::home::Home;
use crate::ids::ProjectSlug;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq as _;

use super::ConfigError;
use crate::machine::MachineId;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum WebhookProtocol {
    Native,
    Github,
    #[serde(rename = "hmac-sha256")]
    HmacSha256,
    Bearer,
}

impl WebhookProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Github => "github",
            Self::HmacSha256 => "hmac-sha256",
            Self::Bearer => "bearer",
        }
    }
}

/// Identity of a home declaring a webhook source, used to check cross-source
/// bearer token uniqueness on the reacting computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhookHome {
    Project(ProjectSlug),
    Company(ProjectSlug),
}

/// Why a declared webhook source cannot verify deliveries on the reacting
/// computer.
#[derive(Debug, thiserror::Error)]
pub enum WebhookAdmissionError {
    #[error("bearer webhooks require an https ingress.url")]
    MissingHttpsIngressUrl,
    #[error(
        "bearer webhooks require an absolute https ingress.url without credentials, query, or fragment"
    )]
    InvalidHttpsIngressUrl,
    #[error("{0}")]
    Secret(#[from] ConfigError),
    #[error("bearer token is shared with another webhook source; configure a dedicated secret")]
    SharedBearerSecret,
}

/// Constant-time secret equality over SHA-256 digests so secret length is not
/// disclosed via timing.
pub fn constant_time_secret_eq(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let a_digest = Sha256::digest(a.as_bytes());
    let b_digest = Sha256::digest(b.as_bytes());
    bool::from(a_digest.as_slice().ct_eq(b_digest.as_slice()))
}

fn event_name_list_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "array",
        "items": {"type": "string", "pattern": "^[a-z][a-z0-9_]*(\\.[a-z][a-z0-9_]*)*$"}
    })
}

/// One event source, under its event domain: how its deliveries are verified and where each one's event name comes from.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("allOf" = [
    {"if": {"required": ["state"], "properties": {"state": {"minItems": 1}}}, "then": {"required": ["subject_from"]}},
    {"not": {"required": ["name", "name_from"]}},
    {"if": {"required": ["verify"], "properties": {"verify": {"enum": ["native", "github"]}}},
     "then": {"not": {"anyOf": [{"required": ["name"]}, {"required": ["name_from"]}]}}},
    {"if": {"required": ["verify"], "properties": {"verify": {"const": "bearer"}}},
     "then": {"required": ["name"], "not": {"required": ["name_from"]}}},
    {"if": {"required": ["verify"], "properties": {"verify": {"const": "hmac-sha256"}}},
     "then": {"required": ["header"], "anyOf": [{"required": ["name"]}, {"required": ["name_from"]}]},
     "else": {"not": {"required": ["header"]}}}
]))]
pub struct WebhookSource {
    /// The signing secret or bearer token every delivery is verified against
    secret: String,
    /// Event names, without the domain, that are external state rather than occurrences; requires `subject_from`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(schema_with = "event_name_list_schema")]
    state: Vec<String>,
    /// The dotted payload field whose nonempty string or number qualifies the source's subject for its state names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    subject_from: Option<String>,
    /// The verification scheme: `native` (`X-Hook-Signature` over instrukt's own `{name, payload}` document), `github` (`X-Hub-Signature-256` and GitHub's normalizer), `hmac-sha256` (the declared `header`, requiring `name` or `name_from`) or `bearer` (`Authorization: Bearer <token>` over HTTPS, requiring fixed `name`); never an unauthenticated fallback.
    #[schemars(with = "WebhookProtocol")]
    verify: String,
    /// The HTTP header carrying the signature; required with `verify: hmac-sha256` and refused with the other schemes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = "^[!#$%&'*+.^_`|~0-9A-Za-z-]+$"))]
    header: Option<String>,
    /// The top-level JSON field whose string value names each delivery's event, normalized to the event-name grammar; only with `verify: hmac-sha256` and exclusive with `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    name_from: Option<String>,
    /// A fixed event name for every delivery, whose body is then passed on unread unless `subject_from` is set; only with `verify: bearer`, which requires it, and `verify: hmac-sha256`; exclusive with `name_from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(regex(pattern = "^[a-z][a-z0-9_]*(\\.[a-z][a-z0-9_]*)*$"))]
    name: Option<String>,
    /// The signing secret or bearer token being rotated out, which verifies too until it is removed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_secret: Option<String>,
}

pub type WebhookSources = BTreeMap<String, WebhookSource>;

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
    /// Optional global inbound conversation routes keyed by opaque route token
    /// (parsed through `Configuration::conversation_routes`).
    #[serde(default)]
    pub conversations: BTreeMap<String, Value>,
    /// Optional global outbound Cloudflare Tunnel declaration
    /// (parsed through `inspect_global_tunnel`).
    #[serde(default)]
    pub tunnel: Option<Value>,
}

/// Whether `url` is a valid `ingress.url`: an absolute `https` address (or
/// loopback `http` address) without credentials, query, or fragment.
pub fn ingress_url_admitted(url: &str) -> bool {
    super::_url::is_admitted(url, super::_url::INGRESS_ENDPOINT)
}

/// What every participating computer's configuration says alike about the
/// ingress. Its port concerns the ingress computer alone and may be absent
/// elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgreedIngress {
    pub computer: MachineId,
    /// The one computer that verifies webhook deliveries and activates
    /// procedures for external facts.
    pub reacting: MachineId,
    pub url: Option<String>,
}

/// The ingress as `raw`, a global layer's `ingress` value, names it; `None`
/// when it names no ingress computer.
pub(super) fn agreed(raw: Option<&Value>) -> Option<AgreedIngress> {
    let text = |key: &str| raw?.get(key).and_then(Value::as_str);
    Some(AgreedIngress {
        computer: text("computer").and_then(MachineId::parse)?,
        reacting: reacting(raw)?,
        url: text("url").map(str::to_owned),
    })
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
    if let Some(domain) = raw.as_mapping().and_then(|sources| {
        sources.iter().find_map(|(domain, source)| {
            (source.is_mapping() && source.get("verify").is_none())
                .then(|| domain.as_str().filter(|domain| webhook_domain(domain)))
                .flatten()
        })
    }) {
        return Err(invalid(
            &format!("webhooks.{domain}.verify"),
            "is required: native, github, hmac-sha256 or bearer",
        ));
    }
    // Do not include serde's error: a malformed declaration may contain literal material.
    let sources: WebhookSources = serde_yaml_ng::from_value(raw.clone()).map_err(|_| invalid("webhooks", "expected domain-keyed source maps with required secret and verify, and optional previous_secret, header, name_from, name, state or subject_from"))?;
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
        if protocol == WebhookProtocol::Bearer
            && (source.name.is_none() || source.name_from.is_some())
        {
            return Err(invalid(
                &key,
                "verify: bearer requires a fixed name and does not admit name_from",
            ));
        }
        let declared_names =
            usize::from(source.name.is_some()) + usize::from(source.name_from.is_some());
        let named_by_sender = matches!(protocol, WebhookProtocol::Native | WebhookProtocol::Github);
        if declared_names != usize::from(!named_by_sender) {
            return Err(invalid(
                &key,
                "verify: hmac-sha256 requires exactly one of name and name_from; verify: native and verify: github take their event's name from the delivery and admit neither",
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
                "hmac-sha256 requires a valid HTTP header name; native, github and bearer use their built-in headers",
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
    // A bearer source's secret references must stay dedicated to that one source
    // within its declaring home so one credential cannot authenticate another
    // webhook or sign requests for a sibling HMAC source.
    for (domain, source) in &sources {
        if source.protocol()? != WebhookProtocol::Bearer {
            continue;
        }
        let bearer_refs: Vec<&str> = source.secret_references().collect();
        for (other_domain, other) in &sources {
            if other_domain == domain {
                continue;
            }
            if other
                .secret_references()
                .any(|other_ref| bearer_refs.contains(&other_ref))
            {
                return Err(invalid(
                    &format!("webhooks.{domain}"),
                    "verify: bearer secret references cannot be shared with another webhook source",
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
            "bearer" => Ok(WebhookProtocol::Bearer),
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
                "unknown verification scheme (expected native, github, hmac-sha256 or bearer)",
            )),
        }
    }

    pub fn signature_header(&self) -> Option<&str> {
        match self.protocol().ok()? {
            WebhookProtocol::Native => Some("X-Hook-Signature"),
            WebhookProtocol::Github => Some("X-Hub-Signature-256"),
            WebhookProtocol::HmacSha256 => self.header.as_deref(),
            WebhookProtocol::Bearer => None,
        }
    }

    fn secret_references(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.secret.as_str()).chain(self.previous_secret.as_deref())
    }

    pub fn name_from(&self) -> Option<&str> {
        self.name_from.as_deref()
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The signing or bearer values, resolved from the declaring home's
    /// protected file alone: the machine's for a project source, the company
    /// home's own for a company source.
    pub fn resolve(
        &self,
        home: &Home,
        secrets: &super::SecretSource,
    ) -> Result<SigningSecrets, ConfigError> {
        let protocol = self.protocol()?;
        let current = super::resolve_secret_from(home, secrets, &self.secret)?;
        let previous = self
            .previous_secret
            .as_deref()
            .map(|r| super::resolve_secret_from(home, secrets, r))
            .transpose()?;
        if protocol == WebhookProtocol::Bearer {
            if !super::_secrets::is_valid_bearer_token(&current) {
                return Err(invalid(
                    &self.secret,
                    &format!(
                        "{}: bearer token must be nonempty visible ASCII without whitespace or control characters",
                        secrets.label()
                    ),
                ));
            }
            if let Some((ref_text, value)) =
                self.previous_secret.as_deref().zip(previous.as_deref())
                && !super::_secrets::is_valid_bearer_token(value)
            {
                return Err(invalid(
                    ref_text,
                    &format!(
                        "{}: bearer token must be nonempty visible ASCII without whitespace or control characters",
                        secrets.label()
                    ),
                ));
            }
        }
        Ok(SigningSecrets { current, previous })
    }

    /// Admission step 1: enforce what the scheme requires (strict `https`
    /// `ingress.url` for `verify: bearer`) and resolve secrets. Signed schemes
    /// do not inspect `ingress`.
    pub fn resolve_admitted(
        &self,
        home: &Home,
        ingress: &AgreedIngress,
        secrets: &super::SecretSource,
    ) -> Result<SigningSecrets, WebhookAdmissionError> {
        let protocol = self.protocol()?;
        if protocol == WebhookProtocol::Bearer {
            match ingress.url.as_deref() {
                None => return Err(WebhookAdmissionError::MissingHttpsIngressUrl),
                Some(url) if !super::https_ingress_url_admitted(url) => {
                    return Err(WebhookAdmissionError::InvalidHttpsIngressUrl);
                }
                Some(_) => {}
            }
        }
        Ok(self.resolve(home, secrets)?)
    }

    /// Admission step 2: verify a bearer source's resolved token(s) do
    /// not match any other readable webhook source's secret across the
    /// declaring home, registered projects, and company homes.
    pub fn check_bearer_uniqueness(
        &self,
        home: &Home,
        target_home: Option<&WebhookHome>,
        domain: &str,
        resolved: &SigningSecrets,
        current_home_sources: Option<(&WebhookSources, &super::SecretSource)>,
    ) -> Result<(), WebhookAdmissionError> {
        if self.protocol()? == WebhookProtocol::Bearer
            && bearer_secret_conflicts(home, target_home, domain, resolved, current_home_sources)
        {
            return Err(WebhookAdmissionError::SharedBearerSecret);
        }
        Ok(())
    }

    /// Whether this source can verify deliveries on the reacting computer: what
    /// its scheme requires, secret resolution, and cross-source bearer uniqueness.
    pub fn admit(
        &self,
        home: &Home,
        ingress: &AgreedIngress,
        target_home: Option<&WebhookHome>,
        domain: &str,
        secrets: &super::SecretSource,
        current_home_sources: Option<(&WebhookSources, &super::SecretSource)>,
    ) -> Result<SigningSecrets, WebhookAdmissionError> {
        let resolved = self.resolve_admitted(home, ingress, secrets)?;
        self.check_bearer_uniqueness(home, target_home, domain, &resolved, current_home_sources)?;
        Ok(resolved)
    }
}

impl SigningSecrets {
    fn values(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.current.as_str()).chain(self.previous.as_deref())
    }
}

fn secrets_overlap(a: &SigningSecrets, b: &SigningSecrets) -> bool {
    let mut matched = false;
    for left in a.values() {
        for right in b.values() {
            matched |= constant_time_secret_eq(left, right);
        }
    }
    matched
}

/// Whether any resolved current or previous secret of `(target_home, target_domain)`
/// equals any resolved current or previous secret of another readable webhook
/// source in the same home or across registered projects and company homes on
/// this computer.
pub fn bearer_secret_conflicts(
    home: &Home,
    target_home: Option<&WebhookHome>,
    target_domain: &str,
    target_secrets: &SigningSecrets,
    current_home_sources: Option<(&WebhookSources, &super::SecretSource)>,
) -> bool {
    let mut conflict = false;
    if let Some((sources, secret_source)) = current_home_sources {
        for (other_domain, other_source) in sources {
            if other_domain == target_domain {
                continue;
            }
            if let Ok(other_secrets) = other_source.resolve(home, secret_source) {
                conflict |= secrets_overlap(target_secrets, &other_secrets);
            }
        }
    }
    if let Ok(records) = crate::publication::PublishedRecord::load_all(home) {
        for record in records {
            let other_home = WebhookHome::Project(record.project.clone());
            if current_home_sources.is_some() && target_home == Some(&other_home) {
                continue;
            }
            let Ok(config) = super::Configuration::load_from_files(home, Some(&record.checkout))
            else {
                continue;
            };
            let Ok(sources) = config.webhooks() else {
                continue;
            };
            for (other_domain, other_source) in sources {
                if target_home == Some(&other_home) && other_domain == target_domain {
                    continue;
                }
                if let Ok(other_secrets) = other_source.resolve(home, &super::SecretSource::Machine)
                {
                    conflict |= secrets_overlap(target_secrets, &other_secrets);
                }
            }
        }
    }
    if let Ok(companies) = super::company_folders(home) {
        for (company_name, _) in companies {
            let other_home = WebhookHome::Company(company_name.clone());
            if current_home_sources.is_some() && target_home == Some(&other_home) {
                continue;
            }
            let Ok(config) = super::Configuration::load_company_from_file(home, &company_name)
            else {
                continue;
            };
            let Ok(sources) = config.webhooks() else {
                continue;
            };
            let secret_source = super::SecretSource::Company(company_name);
            for (other_domain, other_source) in sources {
                if target_home == Some(&other_home) && other_domain == target_domain {
                    continue;
                }
                if let Ok(other_secrets) = other_source.resolve(home, &secret_source) {
                    conflict |= secrets_overlap(target_secrets, &other_secrets);
                }
            }
        }
    }
    conflict
}

/// The editor schema of `layer`'s `webhooks`, a project layer's or a company
/// home's: the two differ only in the home a source's endpoint and its
/// signing references belong to.
pub(super) fn editor_schema(layer: super::LayerKind) -> serde_json::Value {
    use super::_schema::{apply_secret_ref, schema_for};
    use serde_json::json;
    let endpoint = match layer {
        super::LayerKind::Company => "/hooks/inbound/company/<name>/<domain>",
        super::LayerKind::Global | super::LayerKind::Project => {
            "/hooks/inbound/project/<slug>/<domain>"
        }
    };
    let mut schema = schema_for::<WebhookSources>();
    schema["description"] = json!(format!(
        "Inbound event sources, keyed by event domain (`[a-z][a-z0-9_]*`); deliveries for a \
         declared domain arrive at `{endpoint}` and are verified on the computer that reacts to \
         external facts, and a delivery's event type is `<domain>.<name>`."
    ));
    schema["propertyNames"] = json!({"pattern": "^[a-z][a-z0-9_]*$"});
    if let Some(props) = schema["additionalProperties"]["properties"].as_object_mut() {
        for field in ["secret", "previous_secret"] {
            if let Some(prop) = props.get_mut(field)
                && let Ok(mut sub) = schemars::Schema::try_from(prop.clone())
            {
                apply_secret_ref(&mut sub, layer);
                *prop = sub.to_value();
            }
        }
    }
    schema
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
    use super::{ConfigError, parse, webhook_name};

    #[test]
    fn event_name_segments_must_start_with_a_lowercase_letter() {
        assert!(!webhook_name("Paid"));
    }

    #[test]
    fn event_name_segments_admit_only_lowercase_digits_and_underscore() {
        assert!(!webhook_name("paid-1"));
    }

    fn refuses(declaration: &str, key: &str) {
        let raw = serde_yaml_ng::from_str(declaration).unwrap();
        match parse(Some(&raw)).unwrap_err() {
            ConfigError::InvalidValue {
                key: actual_key, ..
            } => assert_eq!(actual_key, key),
            error => panic!("unexpected finding: {error}"),
        }
    }

    #[test]
    fn a_missing_secret_reference_is_refused() {
        refuses("{erp: {verify: native}}", "webhooks");
    }

    #[test]
    fn a_missing_verification_scheme_is_refused_at_its_source() {
        refuses("{erp: {secret: '${HOOK_KEY}'}}", "webhooks.erp.verify");
    }

    #[test]
    fn a_native_source_admits_no_name() {
        refuses(
            "{erp: {verify: native, secret: '${HOOK_KEY}', name: paid}}",
            "webhooks.erp",
        );
    }

    #[test]
    fn a_generic_source_requires_a_name() {
        refuses(
            "{erp: {verify: hmac-sha256, header: X-Sig, secret: '${HOOK_KEY}'}}",
            "webhooks.erp",
        );
    }

    #[test]
    fn github_names_cannot_be_overridden() {
        refuses(
            "{github: {verify: github, secret: '${HOOK_KEY}', name: push}}",
            "webhooks.github",
        );
    }

    #[test]
    fn a_declared_previous_reference_cannot_be_null() {
        refuses(
            "{erp: {verify: native, secret: '${HOOK_KEY}', previous_secret: null}}",
            "webhooks",
        );
    }

    #[test]
    fn conflicting_name_sources_are_findings() {
        refuses(
            "{erp: {verify: hmac-sha256, header: X-Sig, secret: '${HOOK_KEY}', name: paid, name_from: type}}",
            "webhooks.erp",
        );
    }

    #[test]
    fn generic_hmac_requires_a_signature_header() {
        refuses(
            "{erp: {verify: hmac-sha256, secret: '${HOOK_KEY}', name: paid}}",
            "webhooks.erp",
        );
    }

    #[test]
    fn fixed_names_must_match_the_name_grammar() {
        refuses(
            "{erp: {verify: hmac-sha256, header: X-Sig, secret: '${HOOK_KEY}', name: invoice..paid}}",
            "webhooks.erp",
        );
    }

    #[test]
    fn declared_domains_must_be_single_valid_segments() {
        refuses(
            "{er.p: {verify: native, secret: '${HOOK_KEY}'}}",
            "webhooks",
        );
    }

    #[test]
    fn bearer_requires_a_fixed_event_name() {
        refuses(
            "{studio: {verify: bearer, secret: '${STUDIO_TOKEN}'}}",
            "webhooks.studio",
        );
    }

    #[test]
    fn bearer_refuses_name_from() {
        refuses(
            "{studio: {verify: bearer, secret: '${STUDIO_TOKEN}', name_from: type}}",
            "webhooks.studio",
        );
    }

    #[test]
    fn bearer_refuses_custom_header() {
        refuses(
            "{studio: {verify: bearer, header: X-Token, secret: '${STUDIO_TOKEN}', name: saved}}",
            "webhooks.studio",
        );
    }

    #[test]
    fn bearer_accepts_fixed_name_and_optional_previous_secret() {
        let raw = serde_yaml_ng::from_str(
            "{studio: {verify: bearer, secret: '${STUDIO_TOKEN}', previous_secret: '${STUDIO_OLD}', name: document.saved}}",
        )
        .unwrap();
        let parsed = parse(Some(&raw)).unwrap();
        let source = &parsed["studio"];
        assert_eq!(source.protocol().unwrap(), super::WebhookProtocol::Bearer);
        assert_eq!(source.name(), Some("document.saved"));
        assert_eq!(source.signature_header(), None);
    }

    #[test]
    fn bearer_refuses_shared_secret_reference_with_sibling_sources() {
        refuses(
            "{studio: {verify: bearer, secret: '${SHARED}', name: saved}, other: {verify: bearer, secret: '${SHARED}', name: run}}",
            "webhooks.other",
        );
        refuses(
            "{studio: {verify: bearer, secret: '${SHARED}', name: saved}, erp: {verify: native, secret: '${SHARED}'}}",
            "webhooks.studio",
        );
        refuses(
            "{studio: {verify: bearer, secret: '${NEW}', previous_secret: '${SHARED}', name: saved}, erp: {verify: native, secret: '${SHARED}'}}",
            "webhooks.studio",
        );
        // Signed sources continue to allow shared references.
        let signed = serde_yaml_ng::from_str(
            "{erp: {verify: native, secret: '${SHARED}'}, github: {verify: github, secret: '${SHARED}'}}",
        )
        .unwrap();
        assert!(parse(Some(&signed)).is_ok());
    }

    #[test]
    fn bearer_resolve_rejects_whitespace_while_signed_allows_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf());
        let instrukt_dir = dir.path().join(".instrukt");
        std::fs::create_dir_all(&instrukt_dir).unwrap();
        let secrets_path = instrukt_dir.join("secrets.env");
        std::fs::write(
            &secrets_path,
            "SPACED=\"has space\"\nCLEAN=\"tok-123_abc\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&secrets_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let bearer_bad: super::WebhookSource =
            serde_yaml_ng::from_str("{verify: bearer, secret: '${SPACED}', name: saved}").unwrap();
        assert!(
            bearer_bad
                .resolve(&home, &crate::config::SecretSource::Machine)
                .is_err()
        );

        let bearer_ok: super::WebhookSource =
            serde_yaml_ng::from_str("{verify: bearer, secret: '${CLEAN}', name: saved}").unwrap();
        assert!(
            bearer_ok
                .resolve(&home, &crate::config::SecretSource::Machine)
                .is_ok()
        );

        let signed: super::WebhookSource =
            serde_yaml_ng::from_str("{verify: native, secret: '${SPACED}'}").unwrap();
        assert!(
            signed
                .resolve(&home, &crate::config::SecretSource::Machine)
                .is_ok()
        );
    }

    #[test]
    fn admission_enforces_https_and_bearer_uniqueness() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf());
        let instrukt_dir = dir.path().join(".instrukt");
        std::fs::create_dir_all(&instrukt_dir).unwrap();
        let secrets_path = instrukt_dir.join("secrets.env");
        std::fs::write(
            &secrets_path,
            "TOK_A=\"same-token\"\nTOK_B=\"same-token\"\nTOK_C=\"unique-token\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&secrets_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let sources: super::WebhookSources = serde_yaml_ng::from_str(
            "{a: {verify: bearer, secret: '${TOK_A}', name: run}, b: {verify: bearer, secret: '${TOK_B}', name: run}, c: {verify: bearer, secret: '${TOK_C}', name: run}}",
        )
        .unwrap();
        let computer = crate::machine::MachineId::parse("abcdef0123456789").unwrap();
        let no_url = super::AgreedIngress {
            reacting: computer.clone(),
            computer,
            url: None,
        };
        assert!(matches!(
            sources["c"].admit(
                &home,
                &no_url,
                None,
                "c",
                &crate::config::SecretSource::Machine,
                Some((&sources, &crate::config::SecretSource::Machine)),
            ),
            Err(super::WebhookAdmissionError::MissingHttpsIngressUrl)
        ));

        let http_url = super::AgreedIngress {
            url: Some("http://127.0.0.1:8765".into()),
            ..no_url.clone()
        };
        assert!(matches!(
            sources["c"].admit(
                &home,
                &http_url,
                None,
                "c",
                &crate::config::SecretSource::Machine,
                Some((&sources, &crate::config::SecretSource::Machine)),
            ),
            Err(super::WebhookAdmissionError::InvalidHttpsIngressUrl)
        ));

        let https_url = super::AgreedIngress {
            url: Some("https://hooks.example.test".into()),
            ..no_url
        };
        assert!(matches!(
            sources["a"].admit(
                &home,
                &https_url,
                None,
                "a",
                &crate::config::SecretSource::Machine,
                Some((&sources, &crate::config::SecretSource::Machine)),
            ),
            Err(super::WebhookAdmissionError::SharedBearerSecret)
        ));
        assert!(
            sources["c"]
                .admit(
                    &home,
                    &https_url,
                    None,
                    "c",
                    &crate::config::SecretSource::Machine,
                    Some((&sources, &crate::config::SecretSource::Machine)),
                )
                .is_ok()
        );
    }
}
