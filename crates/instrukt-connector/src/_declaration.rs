//! A kind's declaration as data, and the values one company declared.
use std::borrow::Cow;
use std::collections::BTreeMap;

use url::{Host, Url};

/// How a connector kind receives external messages from its provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// The connector opens an outbound connection to its provider (for example,
    /// Slack Socket Mode) and requires no inbound public route.
    Connection,
    /// The connector receives provider-initiated HTTP POST requests on a
    /// configured global `ingress.conversations.<route>` endpoint.
    /// `registration_fields` names the exact public registration identifiers
    /// (such as `tenant_id` and `app_id`) that must match between the global
    /// route and the company's committed connector declaration.
    Push {
        registration_fields: &'static [&'static str],
    },
}

impl Transport {
    /// Whether this kind receives provider-initiated HTTP POST requests.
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
            } => registration_fields,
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
    /// Exact `https://<host>` origin without credentials, non-default port,
    /// path, query, fragment, or IP literal. When `allowed_host_suffixes` is
    /// non-empty, the host must match one of those suffixes (exact or subdomain).
    HttpsOrigin {
        allowed_host_suffixes: &'static [&'static str],
    },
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
            } => is_https_origin(trimmed, allowed_host_suffixes),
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
                if allowed_host_suffixes.is_empty() {
                    Cow::Borrowed("^https://[A-Za-z0-9.-]+/?$")
                } else {
                    let escaped: Vec<String> = allowed_host_suffixes
                        .iter()
                        .map(|suffix| suffix.replace('.', "\\."))
                        .collect();
                    Cow::Owned(format!(
                        "^https://([A-Za-z0-9-]+\\.)*({})/?$",
                        escaped.join("|")
                    ))
                }
            }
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
            } => {
                if allowed_host_suffixes.is_empty() {
                    Cow::Borrowed("an exact HTTPS origin (`https://<host>`)")
                } else {
                    Cow::Owned(format!(
                        "an approved HTTPS origin (`https://<host>` under {})",
                        allowed_host_suffixes.join(", ")
                    ))
                }
            }
        }
    }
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
    let lower = domain.to_ascii_lowercase();
    if lower.is_empty() || lower.starts_with('.') || lower.ends_with('.') {
        return false;
    }
    if allowed_host_suffixes.is_empty() {
        return true;
    }
    allowed_host_suffixes.iter().any(|suffix| {
        let suffix = suffix.to_ascii_lowercase();
        lower == suffix
            || lower
                .strip_suffix(&suffix)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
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
