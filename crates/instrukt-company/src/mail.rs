//! Internal provider-neutral transactional SMTP delivery for a company
//! (`project/instrukt/spec/feature/company/mail-delivery`).
//!
//! Invoked directly by deterministic platform flows (such as email-wall
//! verification links, late widget replies, and owner notifications for
//! companies without a messaging platform). There is no host email daemon,
//! no email MCP service, no agent-facing CLI, and no local pre-effect outbox.

mod _smtp;
mod _templates;

use std::collections::BTreeMap;
use std::time::Duration;

use instrukt_core::config::{AdmittedCompany, EmailAdmission, EmailTlsMode, Finding};
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::CallMeter;
use thiserror::Error;

/// Directory inside a company home repository holding committed transactional
/// template overrides (`email-templates/<name>.yaml`).
pub const EMAIL_TEMPLATES_DIR: &str = "email-templates";

/// Default per-attempt timeout for outbound SMTP delivery.
pub const DEFAULT_SMTP_TIMEOUT: Duration = Duration::from_secs(30);

/// Execution context for one outbound transactional email send.
#[derive(Debug, Clone, Copy)]
pub struct MailContext<'a> {
    /// Host outside-call meter recording each attempted SMTP submission.
    pub meter: &'a CallMeter,
    /// Stable identifier of the deterministic platform flow invoking delivery
    /// (for example `"help_desk_flow"`, `"website_chat_widget"`, `"lead_pickup"`).
    pub caller: &'a str,
    /// Per-attempt timeout covering connection, TLS handshake, auth, and DATA.
    pub timeout: Duration,
    extra_root_ca_der: Option<&'a [u8]>,
}

impl<'a> MailContext<'a> {
    /// Builds a default mail delivery context with `DEFAULT_SMTP_TIMEOUT` and
    /// standard WebPKI certificate verification.
    pub fn new(meter: &'a CallMeter, caller: &'a str) -> Self {
        Self {
            meter,
            caller,
            timeout: DEFAULT_SMTP_TIMEOUT,
            extra_root_ca_der: None,
        }
    }

    /// Overrides the per-attempt SMTP timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Adds an extra trusted DER-encoded root CA certificate while keeping full
    /// certificate and hostname verification active (used by loopback TLS tests
    /// or private-CA test harnesses).
    pub fn with_extra_root_ca_der(mut self, der: &'a [u8]) -> Self {
        self.extra_root_ca_der = Some(der);
        self
    }
}

/// One transactional email request addressed to a single recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailRequest {
    /// Single recipient email address (with optional display name).
    pub to: String,
    /// Either direct subject/body content or a named provider-neutral template.
    pub body: MailBody,
}

/// Content of a transactional email request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailBody {
    /// Direct transactional email with caller-supplied subject and body.
    Direct {
        subject: String,
        text: String,
        html: Option<String>,
    },
    /// Named template resolved from the company's committed `email-templates/`
    /// overrides first, falling back to shipped defaults only on absence.
    Template {
        name: String,
        variables: BTreeMap<String, serde_json::Value>,
        /// Optional literal subject override (never re-evaluated as a template).
        subject_override: Option<String>,
    },
}

/// Which template source produced a templated email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateSource {
    /// Committed override in the company home repository at the admitted commit.
    CompanyOverride { commit: String, path: String },
    /// Shipped default template bundled with `instrukt`.
    ShippedDefault { name: String },
}

/// Summary returned when the company's SMTP relay accepts a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailDelivery {
    pub company: ProjectSlug,
    pub host: String,
    pub port: u16,
    pub tls: EmailTlsMode,
    pub from: String,
    pub to: String,
    pub template_source: Option<TemplateSource>,
}

/// Fail-closed errors returned by [`send`]. Never includes SMTP passwords,
/// secret material, or raw unsanitized SMTP provider responses.
#[derive(Debug, Error)]
pub enum MailError {
    #[error(
        "company `{company}` has no outbound email configured; set `email` in `~/.instrukt/companies/{company}/company.yaml` and store its SMTP password in the company home's `secrets.env`"
    )]
    NotConfigured { company: ProjectSlug },

    #[error(
        "company `{company}` outbound email is withheld due to {} configuration finding(s): {}",
        findings.len(),
        summarize_findings(findings)
    )]
    ConfigWithheld {
        company: ProjectSlug,
        findings: Vec<Finding>,
    },

    #[error("invalid outbound email `{field}`: {detail}")]
    InvalidInput { field: &'static str, detail: String },

    #[error(
        "email template `{name}` not found in company committed `email-templates/{name}.yaml` or shipped defaults"
    )]
    TemplateNotFound { name: String },

    #[error("invalid email template `{name}`: {detail}")]
    TemplateInvalid { name: String, detail: String },

    #[error("failed to render email template `{name}`: {detail}")]
    TemplateRender { name: String, detail: String },

    #[error("TLS failure connecting to SMTP relay `{host}:{port}`: {detail}")]
    TlsFailed {
        host: String,
        port: u16,
        detail: String,
    },

    #[error(
        "SMTP relay `{host}:{port}` rejected authentication{}",
        format_optional_code(*code)
    )]
    AuthFailed {
        host: String,
        port: u16,
        code: Option<u16>,
    },

    #[error(
        "SMTP relay `{host}:{port}` rejected message ({}, status {code})",
        if *transient { "transient" } else { "permanent" }
    )]
    Rejected {
        host: String,
        port: u16,
        code: u16,
        transient: bool,
    },

    #[error("failed to connect to SMTP relay `{host}:{port}`: {detail}")]
    ConnectionFailed {
        host: String,
        port: u16,
        detail: String,
    },

    #[error("SMTP delivery to `{host}:{port}` timed out")]
    Timeout { host: String, port: u16 },

    #[error("SMTP delivery outcome to `{host}:{port}` is uncertain: {detail}")]
    DeliveryUncertain {
        host: String,
        port: u16,
        detail: String,
    },
}

fn summarize_findings(findings: &[Finding]) -> String {
    findings
        .iter()
        .map(|f| format!("{}: {}", f.key, f.message))
        .collect::<Vec<_>>()
        .join("; ")
}

fn format_optional_code(code: Option<u16>) -> String {
    match code {
        Some(c) => format!(" (status {c})"),
        None => String::new(),
    }
}

/// Delivers one transactional email for `company` directly through its admitted
/// SMTP relay, recording one charged `"smtp"` call on `ctx.meter` per network
/// delivery attempt (zero calls on local config/input/template refusal).
pub async fn send(
    company: &AdmittedCompany,
    request: &MailRequest,
    ctx: &MailContext<'_>,
) -> Result<MailDelivery, MailError> {
    if ctx.caller.trim().is_empty() {
        return Err(MailError::InvalidInput {
            field: "caller",
            detail: "caller identifier cannot be blank".into(),
        });
    }

    let config = match &company.email {
        EmailAdmission::Admitted(config) => config,
        EmailAdmission::Unconfigured => {
            return Err(MailError::NotConfigured {
                company: company.name.clone(),
            });
        }
        EmailAdmission::Withheld(findings) => {
            return Err(MailError::ConfigWithheld {
                company: company.name.clone(),
                findings: findings.clone(),
            });
        }
    };

    let rendered = match &request.body {
        MailBody::Direct {
            subject,
            text,
            html,
        } => _templates::validate_direct(subject, text, html.as_deref())?,
        MailBody::Template {
            name,
            variables,
            subject_override,
        } => {
            _templates::resolve_and_render(company, name, variables, subject_override.as_deref())
                .await?
        }
    };

    _smtp::deliver(&company.name, config, &request.to, rendered, ctx).await
}
