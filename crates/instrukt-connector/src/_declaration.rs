//! A kind's declaration as data, and the values one company declared.
use std::borrow::Cow;
use std::collections::BTreeMap;

use url::{Host, Url};

use crate::_channels::ALL_MEMBERS;

/// How a connector kind receives external messages from its provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// The connector runs a long-lived `listen()` loop inside `instrukt run`
    /// (for example, an outbound Socket Mode connection for Slack or a
    /// guest-local loopback HTTP/SSE listener for Website Chat behind an
    /// outbound tunnel) and does not use `ingress.conversations`.
    Connection,
    /// The connector receives provider-initiated HTTP deliveries on a
    /// configured global `ingress.conversations.<route>` endpoint.
    /// `registration_fields` names the exact public registration identifiers
    /// (such as `tenant_id` and `app_id`, or `phone_number_id`) that must match
    /// between the global route and the company's committed connector
    /// declaration. `supports_handshake` enables bodyless `GET` subscription
    /// verification handshakes on the route. `verification_secrets` names the
    /// narrow subset of company `Rule::SecretReference` fields resolved from
    /// the declaring company's secrets file solely to authenticate inbound
    /// webhooks (never posting credentials).
    Push {
        registration_fields: &'static [&'static str],
        supports_handshake: bool,
        verification_secrets: &'static [&'static str],
    },
}

impl Transport {
    /// Whether this kind receives provider-initiated HTTP deliveries.
    pub const fn is_push(self) -> bool {
        matches!(self, Self::Push { .. })
    }

    /// The exact public registration identifier field names required to match
    /// a route to this kind's company declaration; empty for outbound
    /// connection kinds.
    pub const fn registration_fields(self) -> &'static [&'static str] {
        match self {
            Self::Connection => &[],
            Self::Push {
                registration_fields,
                ..
            } => registration_fields,
        }
    }

    /// Whether this push kind accepts bodyless `GET` webhook subscription
    /// verification handshakes on `/hooks/inbound/conversations/<route>`.
    pub const fn supports_handshake(self) -> bool {
        match self {
            Self::Connection => false,
            Self::Push {
                supports_handshake, ..
            } => supports_handshake,
        }
    }

    /// Company `Rule::SecretReference` field names resolved from the declaring
    /// company's secrets file solely for inbound webhook verification.
    pub const fn verification_secrets(self) -> &'static [&'static str] {
        match self {
            Self::Connection => &[],
            Self::Push {
                verification_secrets,
                ..
            } => verification_secrets,
        }
    }
}

/// The fields a kind's `connectors.<kind>` entry takes, as data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Declaration {
    /// The kind's key under `connectors`.
    pub key: &'static str,
    /// How this kind receives messages from its provider.
    pub transport: Transport,
    /// The most characters one posted part of an answer holds for this kind.
    pub message_chars: usize,
    pub fields: &'static [Field],
    /// How a company sets the kind up at its provider: what is created
    /// there, which tokens come from it and the field each one's reference
    /// goes into, and where the agent has to be made present.
    pub setup: &'static str,
    /// The manifest the kind's app is created from at the provider, in full,
    /// when the kind's specification gives one.
    pub manifest: Option<&'static str>,
}

impl Declaration {
    /// Canonical registration identity derived from `declared` for push kinds,
    /// or `None` for outbound connection kinds or missing registration fields.
    pub fn canonical_registration(&self, declared: &Declared) -> Option<String> {
        let fields = self.transport.registration_fields();
        if fields.is_empty() {
            return None;
        }
        let mut map = BTreeMap::new();
        for field in fields {
            let value = declared.text(field)?.trim();
            if value.is_empty() {
                return None;
            }
            map.insert((*field).to_owned(), value.to_owned());
        }
        Some(canonical_registration(self.key, &map))
    }
}

/// Canonical, unambiguous identity string for `(kind, registration)` sorted by
/// field name and length-prefixed so distinct values never collide.
pub fn canonical_registration(kind: &str, registration: &BTreeMap<String, String>) -> String {
    let mut out = format!("{}:{kind}", kind.len());
    for (field, value) in registration {
        out.push('|');
        out.push_str(&field.len().to_string());
        out.push(':');
        out.push_str(field);
        out.push('=');
        out.push_str(&value.len().to_string());
        out.push(':');
        out.push_str(value);
    }
    out
}

/// One field of a declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub name: &'static str,
    pub rule: Rule,
}

/// Syntactic format constraint enforced on [`Rule::Identifier`] and
/// [`Rule::IdentifierSet`] values in schema, validation, and admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentifierFormat {
    /// Any non-blank single-line identifier without control characters.
    Plain,
    /// Canonical hyphenated UUID/GUID (`8-4-4-4-12` hex digits).
    Guid,
    /// Slash-prefixed directory scope (for example `/` or `/<id>`).
    DirectoryScope,
    /// Canonical lowercase `https://<host>` origin (optional trailing `/`)
    /// under one of `allowed_host_suffixes`, without credentials, explicit
    /// port, path, query, fragment, whitespace, or IP literal.
    HttpsOrigin {
        allowed_host_suffixes: &'static [&'static str],
    },
    /// Canonical lowercase `https://<host>` website origin (no trailing `/`,
    /// credentials, explicit port, path, query, fragment, whitespace, or IP
    /// literal) for exact browser `Origin` matching.
    SiteOrigin,
    /// Strict ASCII digit string of length `min..=max` (no whitespace or sign),
    /// for example a Meta WhatsApp Business `phone_number_id`.
    AsciiDigits { min: usize, max: usize },
    /// Strict `v<major>.<minor>` API version segment (`1..=3` ASCII digits per
    /// part, for example `v22.0`) preventing path traversal or malformed paths.
    MajorMinorVersion,
    /// An invited colleague: `members` for every full member, or one email
    /// address.
    Invitee,
    /// A provider's own code: one of the capital letters `first`, then capital
    /// letters and digits, for example Slack's channel id `C0123ABCD`.
    Code { first: &'static str },
}

impl IdentifierFormat {
    /// Whether `value` satisfies this format.
    pub fn is_valid(self, value: &str) -> bool {
        let trimmed = value.trim();
        if trimmed.is_empty() || value.chars().any(char::is_control) {
            return false;
        }
        match self {
            Self::Plain => true,
            Self::Guid => is_guid(trimmed),
            Self::DirectoryScope => {
                trimmed == "/"
                    || trimmed.strip_prefix('/').is_some_and(|rest| {
                        !rest.is_empty() && !rest.contains(['\'', ' ', '\t', '\r', '\n', '?', '#'])
                    })
            }
            Self::HttpsOrigin {
                allowed_host_suffixes,
            } => is_https_origin(value, allowed_host_suffixes),
            Self::SiteOrigin => is_site_origin(value),
            Self::AsciiDigits { min, max } => {
                (min..=max).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
            }
            Self::MajorMinorVersion => is_major_minor_version(value),
            Self::Invitee => value == ALL_MEMBERS || is_email_address(value),
            Self::Code { first } => {
                let mut letters = value.chars();
                letters.next().is_some_and(|letter| first.contains(letter))
                    && value.len() > 1
                    && letters.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            }
        }
    }

    /// ECMA-262 JSON Schema `pattern` corresponding to this format.
    pub fn json_schema_pattern(self) -> Cow<'static, str> {
        match self {
            Self::Plain => Cow::Borrowed("^[^\\n\\r]*\\S[^\\n\\r]*$"),
            Self::Guid => Cow::Borrowed(
                "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$",
            ),
            Self::DirectoryScope => Cow::Borrowed("^/[^\\s'?#]*$"),
            Self::HttpsOrigin {
                allowed_host_suffixes,
            } => {
                let escaped: Vec<String> = allowed_host_suffixes
                    .iter()
                    .map(|suffix| suffix.to_ascii_lowercase().replace('.', "\\."))
                    .collect();
                Cow::Owned(format!(
                    "^https://([a-z0-9-]+\\.)*({})/?$",
                    escaped.join("|")
                ))
            }
            Self::SiteOrigin => Cow::Borrowed(
                "^https://([a-z0-9](?:[a-z0-9-]*[a-z0-9])?\\.)+[a-z][a-z0-9-]*[a-z0-9]$",
            ),
            Self::AsciiDigits { min, max } => Cow::Owned(format!("^[0-9]{{{min},{max}}}$")),
            Self::MajorMinorVersion => Cow::Borrowed("^v[0-9]{1,3}\\.[0-9]{1,3}$"),
            Self::Invitee => Cow::Borrowed("^(members|[^\\s@]+@[^\\s@]+)$"),
            Self::Code { first } => Cow::Owned(format!("^[{first}][A-Z0-9]+$")),
        }
    }

    /// Short human-readable expectation phrase for validation findings.
    pub fn expected_description(self) -> Cow<'static, str> {
        match self {
            Self::Plain => Cow::Borrowed("a non-blank single-line identifier"),
            Self::Guid => Cow::Borrowed("a valid GUID (8-4-4-4-12 hexadecimal)"),
            Self::DirectoryScope => Cow::Borrowed("a directory scope starting with `/`"),
            Self::HttpsOrigin {
                allowed_host_suffixes,
            } => Cow::Owned(format!(
                "an approved lowercase HTTPS origin (`https://<host>` under {})",
                allowed_host_suffixes.join(", ")
            )),
            Self::SiteOrigin => Cow::Borrowed(
                "a canonical lowercase HTTPS website origin (`https://<host>`, no port, path, trailing slash, or IP literal)",
            ),
            Self::AsciiDigits { min, max } => {
                Cow::Owned(format!("between {min} and {max} ASCII digits"))
            }
            Self::MajorMinorVersion => {
                Cow::Borrowed("a `v<major>.<minor>` API version segment (for example `v22.0`)")
            }
            Self::Invitee => Cow::Borrowed("`members` or an email address"),
            Self::Code { first } => Cow::Owned(format!(
                "an id of capital letters and digits starting with {}",
                first
                    .chars()
                    .map(|letter| format!("`{letter}`"))
                    .collect::<Vec<_>>()
                    .join(" or ")
            )),
        }
    }
}

fn is_email_address(value: &str) -> bool {
    value.split_once('@').is_some_and(|(local, domain)| {
        [local, domain]
            .iter()
            .all(|part| !part.is_empty() && !part.contains(|c: char| c == '@' || c.is_whitespace()))
    })
}

fn is_major_minor_version(value: &str) -> bool {
    let Some(rest) = value.strip_prefix('v') else {
        return false;
    };
    let Some((major, minor)) = rest.split_once('.') else {
        return false;
    };
    (1..=3).contains(&major.len())
        && (1..=3).contains(&minor.len())
        && major.bytes().all(|b| b.is_ascii_digit())
        && minor.bytes().all(|b| b.is_ascii_digit())
}

fn is_guid(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn is_https_origin(s: &str, allowed_host_suffixes: &[&str]) -> bool {
    let Ok(url) = Url::parse(s) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
        || url.port().is_some()
    {
        return false;
    }
    let Some(Host::Domain(domain)) = url.host() else {
        return false;
    };
    // Reject inputs `Url::parse` normalizes away (uppercase scheme/host,
    // explicit `:443`, empty `@`, trailing `:`, leading/trailing whitespace,
    // or non-ASCII punycode) so validation matches `json_schema_pattern`.
    let canonical = format!("https://{domain}");
    if s != canonical && s.strip_suffix('/') != Some(canonical.as_str()) {
        return false;
    }
    if !domain.split('.').all(|label| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }) {
        return false;
    }
    allowed_host_suffixes.iter().any(|suffix| {
        let suffix = suffix.to_ascii_lowercase();
        domain == suffix
            || domain
                .strip_suffix(&suffix)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

fn is_site_origin(s: &str) -> bool {
    let Ok(url) = Url::parse(s) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port().is_some()
        || url.path() != "/"
    {
        return false;
    }
    let Some(Host::Domain(domain)) = url.host() else {
        return false;
    };
    let canonical = format!("https://{domain}");
    if s != canonical {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let valid_label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    if !labels.iter().all(|label| valid_label(label)) {
        return false;
    }
    // TLD must start with an ASCII letter and be at least 2 characters so
    // numeric pseudo-hosts never pass.
    labels
        .last()
        .is_some_and(|tld| tld.len() >= 2 && tld.as_bytes()[0].is_ascii_lowercase())
}

/// What a field's value must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// An exact `${NAME}` reference into the home's secrets file; `source`
    /// says where at the provider the value it names comes from.
    SecretReference {
        required: bool,
        source: &'static str,
    },
    /// A positive whole number, `default` when omitted; `meaning` says what
    /// it is, as its finding and editor schema state it.
    PositiveCount { default: u64, meaning: &'static str },
    /// A non-privileged loopback TCP port (`1024..=65535`); `meaning` says
    /// what listener binds it.
    Port {
        required: bool,
        meaning: &'static str,
    },
    /// A non-blank single-line provider identifier (such as a tenant ID,
    /// application ID, directory scope, certificate thumbprint, or HTTPS
    /// origin), `default` when omitted; `meaning` says what it is.
    Identifier {
        required: bool,
        default: Option<&'static str>,
        format: IdentifierFormat,
        meaning: &'static str,
    },
    /// A list of distinct non-blank single-line provider identifiers (such as
    /// security group IDs, directory role IDs, or allowed site IDs).
    IdentifierSet {
        required: bool,
        format: IdentifierFormat,
        meaning: &'static str,
    },
}

/// The values one company declared for a kind, by field name; references
/// stay unresolved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declared {
    values: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Text(String),
    Count(u64),
    Set(Vec<String>),
}

impl Declared {
    /// Declares `name` as the text `value`.
    pub fn insert_text(&mut self, name: &str, value: &str) {
        self.values
            .insert(name.to_owned(), Value::Text(value.to_owned()));
    }

    /// Declares `name` as the count `value`.
    pub fn insert_count(&mut self, name: &str, value: u64) {
        self.values.insert(name.to_owned(), Value::Count(value));
    }

    /// Declares `name` as the identifier set `values` without flattening.
    pub fn insert_set(&mut self, name: &str, values: Vec<String>) {
        self.values.insert(name.to_owned(), Value::Set(values));
    }

    /// The text declared for `name`, if it was declared as text.
    pub fn text(&self, name: &str) -> Option<&str> {
        match self.values.get(name)? {
            Value::Text(value) => Some(value),
            Value::Count(_) | Value::Set(_) => None,
        }
    }

    /// The count declared for `name`, if it was declared as a count.
    pub fn count(&self, name: &str) -> Option<u64> {
        match self.values.get(name)? {
            Value::Count(value) => Some(*value),
            Value::Text(_) | Value::Set(_) => None,
        }
    }

    /// The identifier set declared for `name`, if it was declared as a set.
    pub fn set(&self, name: &str) -> Option<&[String]> {
        match self.values.get(name)? {
            Value::Set(values) => Some(values.as_slice()),
            Value::Text(_) | Value::Count(_) => None,
        }
    }
}
