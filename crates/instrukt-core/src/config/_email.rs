//! Company outbound transactional SMTP configuration (`email` in
//! `~/.instrukt/companies/<name>/company.yaml`)
//! (`project/instrukt/spec/feature/configuration/company-homes`,
//! `project/instrukt/spec/feature/company/mail-delivery`).

use std::fmt;

use lettre::message::Mailbox;
use serde_yaml_ng::Value;

use super::_error::{ConfigError, Finding, FindingDoor, FindingKind};
use super::_interpolate::{join, key_text};
use super::_layer::{Layer, inspected, read_committed_root_document_with_head};
use super::_schema::{KeyFinding, NON_BLANK_PATTERN, PortWire, company_secret_field, schema_for};
use super::_secrets::{SecretSnapshot, SecretSource, SecretValue, reference};
use crate::home::Home;
use crate::ids::ProjectSlug;

/// The top-level company-home key holding outbound SMTP configuration.
pub const EMAIL_KEY: &str = "email";

/// Transport encryption mode for outbound SMTP connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EmailTlsMode {
    /// Upgrade an initial connection via mandatory STARTTLS (e.g. port 587).
    #[default]
    StartTls,
    /// Connect directly over implicit TLS / SMTPS (e.g. port 465).
    Implicit,
}

impl EmailTlsMode {
    /// Parses `"starttls"` or `"implicit"`; refuses any unencrypted or unknown mode.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        match text.trim() {
            "starttls" => Ok(Self::StartTls),
            "implicit" => Ok(Self::Implicit),
            _ => Err("expected `starttls` or `implicit`"),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StartTls => "starttls",
            Self::Implicit => "implicit",
        }
    }
}

/// Default transport encryption mode when `email.tls` is omitted.
pub const DEFAULT_EMAIL_TLS: EmailTlsMode = EmailTlsMode::StartTls;

const REQUIRED_FIELDS: [&str; 5] = ["host", "port", "username", "password", "from"];
const OPTIONAL_FIELDS: [&str; 2] = ["tls", "reply_to"];

/// Validated, admitted company outbound SMTP configuration with its resolved
/// company-home password held solely for SMTP I/O. Never implements `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct EmailConfig {
    pub host: String,
    pub port: u16,
    pub tls: EmailTlsMode,
    pub username: String,
    pub password: SecretValue,
    pub from: String,
    pub reply_to: Option<String>,
}

impl fmt::Debug for EmailConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmailConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field("username", &self.username)
            .field("password", &self.password)
            .field("from", &self.from)
            .field("reply_to", &self.reply_to)
            .finish()
    }
}

/// Three-state admission result for a company home's `email` declaration.
#[derive(Debug, Clone)]
pub enum EmailAdmission {
    /// The company home declares no `email` section.
    Unconfigured,
    /// The `email` section validated and resolved its company-home password.
    Admitted(Box<EmailConfig>),
    /// The `email` section is invalid or its password reference is unresolved;
    /// outbound email is withheld while unrelated company capabilities remain admitted.
    Withheld(Vec<Finding>),
}

/// Whether `finding` belongs to `email` and therefore withholds only outbound
/// email admission while leaving unrelated company capabilities admitted.
pub fn withholds_email(finding: &Finding) -> bool {
    finding.key == EMAIL_KEY || finding.key.starts_with("email.")
}

/// Whether `text` contains ASCII control characters (including CR, LF, NUL)
/// that could inject SMTP headers or corrupt protocol lines.
pub fn has_control_chars(text: &str) -> bool {
    text.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// Validates a single RFC 5322 mailbox string (optionally with a display name,
/// such as `Acme via Instrukt <acme@instrukt.ai>` or `acme@instrukt.ai`),
/// rejecting control characters before parsing.
pub fn parse_mailbox(text: &str) -> Result<Mailbox, &'static str> {
    if has_control_chars(text) {
        return Err("must not contain control characters (such as CR or LF)");
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("cannot be blank");
    }
    trimmed
        .parse::<Mailbox>()
        .map_err(|_| "expected a valid email address (with optional display name)")
}

fn validate_host(text: &str) -> Result<String, &'static str> {
    if has_control_chars(text) {
        return Err("must not contain control characters (such as CR or LF)");
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("cannot be blank");
    }
    if trimmed.chars().any(char::is_whitespace)
        || trimmed.contains("://")
        || trimmed.contains('/')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('@')
        || trimmed.contains('[')
        || trimmed.contains(']')
    {
        return Err("expected a bare SMTP hostname (for example `smtp-relay.brevo.com`)");
    }
    if trimmed.parse::<std::net::IpAddr>().is_ok() {
        return Ok(trimmed.to_owned());
    }
    if trimmed.contains(':') {
        return Err("expected a hostname without a `:port` suffix; set `email.port` separately");
    }
    url::Host::parse(trimmed).map_err(|_| "expected a valid SMTP relay hostname or IP address")?;
    Ok(trimmed.to_owned())
}

fn validate_port(value: &Value) -> Result<u16, &'static str> {
    let Some(raw) = value.as_u64() else {
        return Err("expected an integer TCP port between 1 and 65535");
    };
    let Ok(port) = u16::try_from(raw) else {
        return Err("expected an integer TCP port between 1 and 65535");
    };
    if port == 0 {
        return Err("expected an integer TCP port between 1 and 65535");
    }
    Ok(port)
}

/// Structural findings of a company home's `email` section (without resolving
/// secrets on disk).
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of outbound SMTP settings",
        ));
        return;
    };

    for field in REQUIRED_FIELDS {
        if !map.contains_key(field) {
            out.push(KeyFinding::new(
                &join(path, field),
                FindingKind::Missing,
                format!("missing required outbound email field `{field}`"),
            ));
        }
    }

    for (raw_key, raw_value) in map {
        let field = key_text(raw_key);
        let at = join(path, &field);
        if !REQUIRED_FIELDS.contains(&field.as_str()) && !OPTIONAL_FIELDS.contains(&field.as_str())
        {
            out.push(KeyFinding::new(
                &at,
                FindingKind::UnknownKey,
                format!("unknown key under `{EMAIL_KEY}`"),
            ));
            continue;
        }
        match field.as_str() {
            "host" => match raw_value.as_str() {
                Some(text) => {
                    if let Err(msg) = validate_host(text) {
                        out.push(KeyFinding::new(&at, FindingKind::InvalidValue, msg));
                    }
                }
                None => out.push(KeyFinding::new(
                    &at,
                    FindingKind::InvalidValue,
                    "expected a non-blank SMTP relay hostname string",
                )),
            },
            "port" => {
                if let Err(msg) = validate_port(raw_value) {
                    out.push(KeyFinding::new(&at, FindingKind::InvalidValue, msg));
                }
            }
            "tls" => match raw_value.as_str() {
                Some(text) => {
                    if let Err(msg) = EmailTlsMode::parse(text) {
                        out.push(KeyFinding::new(&at, FindingKind::InvalidValue, msg));
                    }
                }
                None => out.push(KeyFinding::new(
                    &at,
                    FindingKind::InvalidValue,
                    "expected `starttls` or `implicit`",
                )),
            },
            "username" => match raw_value.as_str() {
                Some(text) if !text.trim().is_empty() && !has_control_chars(text) => {}
                Some(text) if has_control_chars(text) => out.push(KeyFinding::new(
                    &at,
                    FindingKind::InvalidValue,
                    "must not contain control characters (such as CR or LF)",
                )),
                _ => out.push(KeyFinding::new(
                    &at,
                    FindingKind::InvalidValue,
                    "expected a non-blank SMTP login username string",
                )),
            },
            "password" => match raw_value.as_str() {
                Some(text) if reference(text).is_some() => {}
                Some(_) => out.push(
                    KeyFinding::new(
                        &at,
                        FindingKind::InvalidValue,
                        "must be a `${NAME}` reference into the company home's secrets.env, never a literal password",
                    )
                    .with_door(FindingDoor::SecretsSet),
                ),
                None => out.push(
                    KeyFinding::new(
                        &at,
                        FindingKind::InvalidValue,
                        "expected a `${NAME}` reference into the company home's secrets.env",
                    )
                    .with_door(FindingDoor::SecretsSet),
                ),
            },
            "from" => match raw_value.as_str() {
                Some(text) => {
                    if let Err(msg) = parse_mailbox(text) {
                        out.push(KeyFinding::new(&at, FindingKind::InvalidValue, msg));
                    }
                }
                None => out.push(KeyFinding::new(
                    &at,
                    FindingKind::InvalidValue,
                    "expected a valid sender email address (with optional display name)",
                )),
            },
            "reply_to" => match raw_value.as_str() {
                Some(text) => {
                    if let Err(msg) = parse_mailbox(text) {
                        out.push(KeyFinding::new(&at, FindingKind::InvalidValue, msg));
                    }
                }
                None => out.push(KeyFinding::new(
                    &at,
                    FindingKind::InvalidValue,
                    "expected a valid reply-to email address (or omit `reply_to`)",
                )),
            },
            _ => {}
        }
    }
}

/// Redacts any literal `email.password` value on configuration read, preserving
/// valid `${NAME}` secret references.
pub(super) fn redact(value: &mut Value) {
    let Some(password) = value
        .get_mut(EMAIL_KEY)
        .and_then(|email| email.get_mut("password"))
    else {
        return;
    };
    if !password.as_str().is_some_and(super::is_secret_reference) {
        *password = Value::String("[redacted]".into());
    }
}

/// Checks that `email.password` resolves to a non-blank entry in the company
/// home's `secrets.env` without disclosing any secret value.
pub(super) fn check_secrets(value: &Value, secrets: &SecretSnapshot, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        return;
    };
    let Some(raw_password) = map.get("password").and_then(Value::as_str) else {
        return;
    };
    if reference(raw_password).is_none() {
        return;
    }
    if let Err(error) = secrets.resolve(raw_password) {
        out.push(
            KeyFinding::new(
                "email.password",
                FindingKind::UnresolvedReference,
                error.to_string(),
            )
            .with_door(FindingDoor::SecretsSet),
        );
    }
}

/// Parses a validated `email` mapping together with its resolved company-home
/// password from `secrets`.
pub(super) fn parse_with_secrets(
    value: &Value,
    secrets: &SecretSnapshot,
) -> Result<EmailConfig, ConfigError> {
    let mut found = Vec::new();
    check(value, EMAIL_KEY, &mut found);
    if let Some(first) = found.first() {
        return Err(ConfigError::InvalidValue {
            key: first.key.clone(),
            message: first.message.clone(),
        });
    }
    let wire: EmailWire =
        serde_yaml_ng::from_value(value.clone()).map_err(|_| ConfigError::InvalidValue {
            key: EMAIL_KEY.into(),
            message: "expected a valid mapping of outbound SMTP settings".into(),
        })?;
    let host = validate_host(&wire.host).map_err(|msg| ConfigError::InvalidValue {
        key: "email.host".into(),
        message: msg.into(),
    })?;
    let port = wire.port.0;
    if port == 0 {
        return Err(ConfigError::InvalidValue {
            key: "email.port".into(),
            message: "expected an integer TCP port between 1 and 65535".into(),
        });
    }
    let tls = match wire.tls {
        Some(EmailTlsModeWire::Starttls) => EmailTlsMode::StartTls,
        Some(EmailTlsModeWire::Implicit) => EmailTlsMode::Implicit,
        None => DEFAULT_EMAIL_TLS,
    };
    let username = wire.username.trim().to_owned();
    let password = SecretValue::new(secrets.resolve(&wire.password)?);
    let from = wire.from.trim().to_owned();
    parse_mailbox(&from).map_err(|msg| ConfigError::InvalidValue {
        key: "email.from".into(),
        message: msg.into(),
    })?;
    let reply_to = match wire.reply_to.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            parse_mailbox(trimmed).map_err(|msg| ConfigError::InvalidValue {
                key: "email.reply_to".into(),
                message: msg.into(),
            })?;
            Some(trimmed.to_owned())
        }
        None => None,
    };
    Ok(EmailConfig {
        host,
        port,
        tls,
        username,
        password,
        from,
        reply_to,
    })
}

/// Admits or withholds `email` independently during company admission, returning
/// the sanitized document value (with invalid `email` stripped so unrelated
/// company settings still pass schema construction) alongside `EmailAdmission`.
pub(super) fn admit_company_email(
    value: &Value,
    email_findings: &[Finding],
    secrets: &SecretSnapshot,
) -> Result<(Value, EmailAdmission), ConfigError> {
    if !email_findings.is_empty() {
        let mut stripped = value.clone();
        if let Some(map) = stripped.as_mapping_mut() {
            map.remove(EMAIL_KEY);
        }
        return Ok((stripped, EmailAdmission::Withheld(email_findings.to_vec())));
    }
    let admission = match value.get(EMAIL_KEY).filter(|v| !v.is_null()) {
        Some(raw_email) => {
            EmailAdmission::Admitted(Box::new(parse_with_secrets(raw_email, secrets)?))
        }
        None => EmailAdmission::Unconfigured,
    };
    Ok((value.clone(), admission))
}

/// Inspects a company home's committed `email` declaration directly against its
/// company-home `secrets.env`.
pub fn inspect_company_email(
    home: &Home,
    company: &ProjectSlug,
) -> Result<EmailAdmission, ConfigError> {
    let dir = home.company_dir(company);
    let layer = Layer::company(company.clone());
    let path = layer.path(home);
    let Some((_, doc)) = read_committed_root_document_with_head(&dir, super::COMPANY_DOCUMENT)?
    else {
        return Ok(EmailAdmission::Unconfigured);
    };
    let inspected_doc = inspected(&layer, &path, doc.value)?;
    let Some(raw) = inspected_doc.get(EMAIL_KEY).filter(|v| !v.is_null()) else {
        return Ok(EmailAdmission::Unconfigured);
    };
    let secrets = SecretSnapshot::read(home, &SecretSource::Company(company.clone()));
    let mut key_findings = Vec::new();
    check(raw, EMAIL_KEY, &mut key_findings);
    check_secrets(raw, &secrets, &mut key_findings);
    if !key_findings.is_empty() {
        let findings = key_findings
            .into_iter()
            .map(|finding| finding.into_finding(path.clone()))
            .collect();
        return Ok(EmailAdmission::Withheld(findings));
    }
    let config = parse_with_secrets(raw, &secrets)?;
    Ok(EmailAdmission::Admitted(Box::new(config)))
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum EmailTlsModeWire {
    Starttls,
    Implicit,
}

fn email_password_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let mut value = schemars::json_schema!({
        "description": "Reference to the company's dedicated SMTP password or key in the company home's `secrets.env` (for example `${BREVO_SMTP_KEY}`); never a literal secret."
    });
    company_secret_field(&mut value);
    value
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct EmailWire {
    /// SMTP relay hostname (for example `smtp-relay.brevo.com`, `smtp.gmail.com`, or `smtp.office365.com`).
    #[schemars(regex(pattern = NON_BLANK_PATTERN))]
    host: String,
    /// SMTP TCP port (`1..=65535`, typically `587` for STARTTLS or `465` for implicit TLS).
    port: PortWire,
    /// Transport encryption mode: `starttls` (default) or `implicit`. Plaintext SMTP is not permitted.
    #[serde(default)]
    #[schemars(extend("default" = "starttls"))]
    tls: Option<EmailTlsModeWire>,
    /// SMTP login username.
    #[schemars(regex(pattern = NON_BLANK_PATTERN))]
    username: String,
    /// `${NAME}` secret reference for the company's SMTP password or key, resolved strictly from this company home's `secrets.env`.
    #[schemars(schema_with = "email_password_schema")]
    password: String,
    /// Sender email address (with optional display name, for example `Acme via Instrukt <acme@instrukt.ai>`).
    #[schemars(regex(pattern = NON_BLANK_PATTERN))]
    from: String,
    /// Optional reply-to email address (with optional display name).
    #[serde(default)]
    #[schemars(regex(pattern = NON_BLANK_PATTERN))]
    reply_to: Option<String>,
}

/// The editor and `instrukt config schema` definition of `email` in `company.yaml`.
pub(super) fn editor_schema() -> serde_json::Value {
    let mut schema = schema_for::<EmailWire>();
    schema["description"] = serde_json::json!(
        "Outbound transactional SMTP delivery settings for this company home. \
         Trial companies use our Brevo SMTP relay (`smtp-relay.brevo.com`, port `587`, `tls: starttls`) \
         with a dedicated per-company SMTP key in `secrets.env` and a per-company `instrukt.ai` sender identity; \
         graduated companies swap in their own SMTP relay (Brevo, Google Workspace, or Microsoft 365) and committed templates."
    );
    schema
}

#[cfg(test)]
mod tests {
    use super::{parse_mailbox, redact, validate_host};

    #[test]
    fn redact_scrubs_literal_password_and_preserves_secret_reference() {
        let mut literal: serde_yaml_ng::Value = serde_yaml_ng::from_str(
            "email:\n  password: literal-secret\n  host: smtp-relay.brevo.com\n",
        )
        .unwrap();
        redact(&mut literal);
        assert_eq!(literal["email"]["password"], "[redacted]");
        assert_eq!(literal["email"]["host"], "smtp-relay.brevo.com");

        let mut secret_ref: serde_yaml_ng::Value =
            serde_yaml_ng::from_str("email:\n  password: '${BREVO_SMTP_KEY}'\n").unwrap();
        redact(&mut secret_ref);
        assert_eq!(secret_ref["email"]["password"], "${BREVO_SMTP_KEY}");
    }

    #[test]
    fn parse_mailbox_and_validate_host_reject_control_chars_and_ports() {
        assert!(parse_mailbox("Acme via Instrukt <acme@instrukt.ai>").is_ok());
        assert!(parse_mailbox("acme@instrukt.ai\r\n").is_err());
        assert!(parse_mailbox("not-an-address").is_err());

        assert_eq!(
            validate_host("smtp-relay.brevo.com").unwrap(),
            "smtp-relay.brevo.com"
        );
        assert_eq!(validate_host("127.0.0.1").unwrap(), "127.0.0.1");
        assert!(validate_host("smtp-relay.brevo.com:587").is_err());
        assert!(validate_host("smtp://smtp-relay.brevo.com").is_err());
        assert!(validate_host("smtp-relay.brevo.com\n").is_err());
        assert!(validate_host("[::1]").is_err());
    }
}
