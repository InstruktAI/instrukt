//! Metadata-only staff alert delivery for fail-closed inbound mail screening
//! and post-review unresolved findings
//! (`project/instrukt/spec/feature/company/inbound-mail-answering`, `UC-IMA4`).
//!
//! Strictly NEVER reproduces untrusted subject text, raw email body text,
//! scanner free-text reasons, or raw MCP error messages in staff alerts.

use std::collections::BTreeMap;
use std::sync::Arc;

use instrukt_connector::{RequestContext, TargetKind, TargetSpec};
use instrukt_core::config::{
    AdmittedCompany, ConnectorAdmit, EmailAdmission, EmailResponderAlertConfig,
    EmailResponderConfig, Env, HelpdeskHandoverConfig, INTERNAL_HANDOVER_CONNECTOR_KINDS,
};
use instrukt_core::home::Home;
use instrukt_outside::CallMeter;
use jiff::Timestamp;
use serde_json::Value;

use crate::RegisteredKind;
use crate::conversations::_outbound::{ConnectorKinds, open_company_connector, split};
use crate::mail::{MailBody, MailContext, MailRequest};

/// Closed metadata-only staff alert categories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaffAlertKind {
    /// Pre-jail extraction or `instrukt is-safe` screening failed closed.
    ScreeningFailedClosed { category: &'static str },
    /// Second review assessment still reported findings (informational only;
    /// never overrides the hard delivery switch).
    UnresolvedReviewFindings {
        findings_count: usize,
        sent_by_hard_switch: bool,
    },
    /// Automatic send suppressed because the same sender reached the rolling
    /// automatic-send loop cap; reply was kept as a draft for staff review.
    AutoSendLoopSuppressed {
        recent_sends: u64,
        window_hours: u64,
    },
}

/// Strictly metadata-only staff alert payload (no subject, no body, no raw
/// scanner/MCP free text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaffAlert {
    pub company: String,
    pub responder_key: String,
    pub mailbox: String,
    pub provider_message_id: String,
    pub thread_id: String,
    pub sender_email: Option<String>,
    pub received_at: Option<String>,
    pub kind: StaffAlertKind,
}

impl StaffAlert {
    /// Renders a concise metadata-only alert text containing zero untrusted
    /// subject/body/reason content.
    pub fn render_metadata_only(&self) -> String {
        let mut lines = Vec::new();
        match self.kind {
            StaffAlertKind::ScreeningFailedClosed { category } => {
                lines.push(format!(
                    "Manual email handling required for company `{}` mailbox `{}` (responder `{}`).",
                    self.company, self.mailbox, self.responder_key
                ));
                lines.push(format!(
                    "Status: blocked before jailed drafting (category: {category}). No draft was created and no reply was sent."
                ));
            }
            StaffAlertKind::UnresolvedReviewFindings {
                findings_count,
                sent_by_hard_switch,
            } => {
                lines.push(format!(
                    "Inbound email review notice for company `{}` mailbox `{}` (responder `{}`).",
                    self.company, self.mailbox, self.responder_key
                ));
                let delivery = if sent_by_hard_switch {
                    "sent per configured send mode"
                } else {
                    "saved as draft per configured draft mode"
                };
                lines.push(format!(
                    "Status: second review assessment retained {findings_count} finding(s); reply was {delivery}."
                ));
            }
            StaffAlertKind::AutoSendLoopSuppressed {
                recent_sends,
                window_hours,
            } => {
                lines.push(format!(
                    "Automatic email send paused for company `{}` mailbox `{}` (responder `{}`).",
                    self.company, self.mailbox, self.responder_key
                ));
                lines.push(format!(
                    "Status: sender already received {recent_sends} automatic send(s) within the last {window_hours}h; reply was saved as a draft to prevent an automated reply loop."
                ));
            }
        }
        lines.push(format!("Message ID: {}", self.provider_message_id));
        lines.push(format!("Thread ID: {}", self.thread_id));
        if let Some(sender) = self.sender_email.as_deref() {
            lines.push(format!("Sender: {sender}"));
        }
        if let Some(received) = self.received_at.as_deref() {
            lines.push(format!("Received: {received}"));
        }
        lines.join("\n")
    }
}

/// Shared runtime context for delivering a staff alert.
pub struct AlertDeliveryContext<'a> {
    pub home: &'a Home,
    pub env: &'a Env,
    pub company: &'a AdmittedCompany,
    pub responder: &'a EmailResponderConfig,
    pub meter: &'a CallMeter,
    pub now: Timestamp,
}

/// Delivery port for staff alerts (production uses internal messaging connector
/// or transactional SMTP; tests may inject a recording sink).
pub trait StaffAlertSink: Send + Sync {
    fn notify(&self, ctx: &AlertDeliveryContext<'_>, alert: &StaffAlert) -> Result<(), String>;
}

/// Production staff alert sink routing `responder.alerts` -> `helpdesk.handover`
/// -> company transactional SMTP `email`.
pub struct CompanyStaffAlertSink {
    pub builders: Vec<RegisteredKind>,
    pub extra_smtp_root_ca_der: Option<Arc<Vec<u8>>>,
}

impl CompanyStaffAlertSink {
    pub fn new(builders: Vec<RegisteredKind>) -> Self {
        Self {
            builders,
            extra_smtp_root_ca_der: None,
        }
    }
}

fn resolved_alert_route(
    company: &AdmittedCompany,
    responder: &EmailResponderConfig,
) -> Option<EmailResponderAlertConfig> {
    if let Some(explicit) = responder.alerts.as_ref() {
        return Some(explicit.clone());
    }
    if let Some(handover) = company.helpdesk.handover.as_ref() {
        return Some(match handover {
            HelpdeskHandoverConfig::Connector { connector, target } => {
                EmailResponderAlertConfig::Connector {
                    connector: connector.clone(),
                    target: target.clone(),
                }
            }
            HelpdeskHandoverConfig::Email(addr) => EmailResponderAlertConfig::Email(addr.clone()),
        });
    }
    if let EmailAdmission::Admitted(email_cfg) = &company.email {
        let dest = email_cfg.reply_to.as_deref().unwrap_or(&email_cfg.from);
        return Some(EmailResponderAlertConfig::Email(dest.to_owned()));
    }
    None
}

impl StaffAlertSink for CompanyStaffAlertSink {
    fn notify(&self, ctx: &AlertDeliveryContext<'_>, alert: &StaffAlert) -> Result<(), String> {
        let AlertDeliveryContext {
            home,
            env,
            company,
            responder,
            meter,
            now,
        } = *ctx;
        let route = resolved_alert_route(company, responder).ok_or_else(|| {
            format!(
                "no staff alert route configured for company `{}` responder `{}`",
                company.name, responder.key
            )
        })?;
        let text = alert.render_metadata_only();
        let extra_ca = self.extra_smtp_root_ca_der.clone();
        match route {
            EmailResponderAlertConfig::Connector { connector, target } => {
                let declared = company
                    .connectors
                    .iter()
                    .find(|c| c.key == connector.as_str())
                    .ok_or_else(|| {
                        format!(
                            "alert connector `{connector}` is not declared for company `{}`",
                            company.name
                        )
                    })?;
                if !INTERNAL_HANDOVER_CONNECTOR_KINDS.contains(&declared.kind.as_str())
                    || declared.admit == ConnectorAdmit::PublicVisitors
                {
                    return Err(format!(
                        "connector `{connector}` (kind `{}`) is not permitted for staff alerts",
                        declared.kind
                    ));
                }
                let env_lookup = |name: &str| env.get(name).map(str::to_owned);
                let gate = instrukt_outside::Gate::new(
                    Arc::new(move || now),
                    Arc::new(std::time::Instant::now),
                    instrukt_outside::Report::log(),
                );
                let client = open_company_connector(
                    home,
                    &company.name,
                    connector.as_str(),
                    ConnectorKinds {
                        builders: &self.builders,
                        meter,
                    },
                    &env_lookup,
                    "email_responder.alerts",
                    gate,
                )
                .map_err(|e| e.to_string())?;
                let spec = TargetSpec::parse(&target).map_err(|e| e.to_string())?;
                instrukt_outside::runtime::block_on(async move {
                    let resolved = client
                        .resolve_target(&spec)
                        .await
                        .map_err(|e| e.to_string())?;
                    match &resolved.kind {
                        TargetKind::Direct { recipient } => client
                            .direct_message(recipient, &text, RequestContext::default())
                            .await
                            .map(|_| ())
                            .map_err(|e| e.to_string()),
                        TargetKind::Channel => {
                            let parts = split(&text, client.limits().message_chars);
                            for part in &parts {
                                client
                                    .answer(
                                        &resolved.conversation,
                                        part,
                                        None,
                                        RequestContext::default(),
                                    )
                                    .await
                                    .map_err(|e| e.to_string())?;
                            }
                            Ok(())
                        }
                    }
                })
                .map_err(|e| e.to_string())?
            }
            EmailResponderAlertConfig::Email(addr) => {
                let mut vars = BTreeMap::new();
                vars.insert(
                    "company_name".into(),
                    Value::String(company.name.to_string()),
                );
                vars.insert(
                    "headline".into(),
                    Value::String("Inbound email manual-handling alert".into()),
                );
                vars.insert("message".into(), Value::String(text));
                instrukt_outside::runtime::block_on(async move {
                    let mut mail_ctx = MailContext::new(meter, "email_responder");
                    if let Some(ca) = extra_ca.as_deref() {
                        mail_ctx = mail_ctx.with_extra_root_ca_der(ca.as_slice());
                    }
                    crate::mail::send(
                        company,
                        &MailRequest {
                            to: addr,
                            body: MailBody::Template {
                                name: "notification".into(),
                                variables: vars,
                                subject_override: None,
                            },
                        },
                        &mail_ctx,
                    )
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
                })
                .map_err(|e| e.to_string())?
            }
        }
    }
}
