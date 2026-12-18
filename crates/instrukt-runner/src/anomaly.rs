//! Operator notification through the configured command or company connector.
//!
//! Security and content invariants:
//! - Shell-command mode receives only `[reference, deep_link?]` as positional
//!   operands; free-text summaries are never passed to a shell.
//! - Connector mode sends a strictly bounded provider-neutral plain-text
//!   message carrying only the reference, available role and home with a
//!   sanitized one-line summary (when present), and optional `http(s)` deep
//!   link — never secrets or raw untrusted payloads. Connector-specific markup
//!   escaping belongs to each connector adapter.
//! - Best-effort runtime deep-link lookups log failures explicitly with full
//!   session identity rather than swallowing errors silently.

use instrukt_core::config::{Configuration, Env, Notify};
use instrukt_core::home::Home;
use instrukt_core::ids::{RoleName, SessionRef};
use jiff::Timestamp;

use crate::interfaces::CompanyPorts;
use crate::runtime::RuntimeAdapter;
use crate::sessions::RUNTIME_COMMAND_TIMEOUT;
use crate::standing::BindingHome;

/// Maximum length in Unicode scalar values for a connector alert summary line.
pub const MAX_SUMMARY_CHARS: usize = 240;

/// Structured operator alert payload shared by runner anomalies and the
/// retained `operator-alert` NATS consumer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorAlert {
    /// Unattended runner anomaly carrying only a session/work reference and
    /// optional runtime deep link (never failure content).
    Anomaly {
        reference: String,
        deep_link: Option<String>,
    },
    Explicit {
        reference: String,
        role: Option<RoleName>,
        home: Option<BindingHome>,
        summary: String,
        deep_link: Option<String>,
    },
    /// Bound standing session requesting operator attention.
    StandingWait {
        session: SessionRef,
        role: RoleName,
        home: BindingHome,
        summary: String,
        deep_link: Option<String>,
    },
}

/// Outcome of attempting to deliver an [`OperatorAlert`] via `runner.notify`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryOutcome {
    /// Alert was delivered through the configured command or company connector.
    Delivered,
    /// `runner.notify` is `'off'` or unset (runtime default).
    Unconfigured,
}

/// Configured operator-alert delivery failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct NotifyError(pub String);

/// Resolve a runtime thread deep link on a best-effort basis, logging failures
/// with full session identity so link outages are never silent.
pub fn best_effort_thread_link(
    adapter: &dyn RuntimeAdapter,
    session: &SessionRef,
) -> Option<String> {
    // Proceeding without a deep link: operator alert delivery must not be dropped
    // when the runtime cannot supply a thread URL.
    match adapter.thread_link(session) {
        Ok(link) => link,
        Err(error) => {
            tracing::warn!(
                event = "operator_alert_thread_link_failed",
                session = %session,
                error = %error,
                "continuing operator alert without thread deep link"
            );
            None
        }
    }
}

/// Sanitize a free-text summary for connector display: collapse control
/// characters, trim, and enforce [`MAX_SUMMARY_CHARS`].
fn sanitize_summary(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(MAX_SUMMARY_CHARS).collect())
}

/// Validate a deep link as an `http://` or `https://` URL with a host.
pub(crate) fn validated_http_link(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    if matches!(parsed.scheme(), "http" | "https") && parsed.has_host() {
        Some(parsed.into())
    } else {
        None
    }
}

/// Format a concise, bounded provider-neutral plain-text operator-alert
/// message for company connector delivery.
pub(crate) fn format_connector_message(alert: &OperatorAlert) -> String {
    let mut lines = Vec::with_capacity(4);

    let (reference, link) = reference_and_link(alert);
    let attention = match alert {
        OperatorAlert::Anomaly { .. } => None,
        OperatorAlert::StandingWait {
            role,
            home,
            summary,
            ..
        } => Some((Some(role), Some(home), summary)),
        OperatorAlert::Explicit {
            role,
            home,
            summary,
            ..
        } => Some((role.as_ref(), home.as_ref(), summary)),
    };
    if let Some((role, home, summary)) = attention {
        let mut title = String::from("Instrukt operator attention needed");
        match (role, home) {
            (Some(role), Some(home)) => title.push_str(&format!(" ({role} · {home})")),
            (Some(role), None) => title.push_str(&format!(" ({role})")),
            (None, Some(home)) => title.push_str(&format!(" ({home})")),
            (None, None) => {}
        }
        lines.push(title);
        if let Some(summary) = sanitize_summary(summary) {
            lines.push(summary);
        }
    } else {
        lines.push("Instrukt anomaly alert".to_owned());
    }
    lines.push(format!("Ref: {reference}"));
    if let Some(link) = link {
        lines.push(format!("Link: {link}"));
    }
    lines.join("\n")
}

fn reference_and_link(alert: &OperatorAlert) -> (String, Option<String>) {
    let (reference, deep_link) = match alert {
        OperatorAlert::Anomaly {
            reference,
            deep_link,
        }
        | OperatorAlert::Explicit {
            reference,
            deep_link,
            ..
        } => (reference.clone(), deep_link),
        OperatorAlert::StandingWait {
            session, deep_link, ..
        } => (session.to_string(), deep_link),
    };
    (
        reference,
        deep_link.as_deref().and_then(validated_http_link),
    )
}

/// Free text is for connector delivery only.
fn shell_operands(alert: &OperatorAlert) -> Vec<String> {
    let (reference, link) = reference_and_link(alert);
    let mut operands = vec![reference];
    if let Some(link) = link {
        operands.push(link);
    }
    operands
}

/// Deliver `alert` via global `runner.notify`.
///
/// Returns `Ok(DeliveryOutcome::Unconfigured)` when `runner.notify` is `'off'`
/// or unset, `Ok(DeliveryOutcome::Delivered)` when delivery succeeds, and
/// `Err(NotifyError)` when a configured command or company connector fails.
pub fn deliver(
    home: &Home,
    config: &Configuration,
    env: &Env,
    company: Option<&dyn CompanyPorts>,
    alert: &OperatorAlert,
    now: Timestamp,
) -> Result<DeliveryOutcome, NotifyError> {
    match config
        .runner_notify()
        .map_err(|err| NotifyError(err.to_string()))?
    {
        Notify::Off | Notify::RuntimeDefault => Ok(DeliveryOutcome::Unconfigured),
        Notify::Command(command) => {
            let owned = shell_operands(alert);
            let operands: Vec<&str> = owned.iter().map(String::as_str).collect();
            let expanded = config
                .expand(&command, env)
                .map_err(|err| NotifyError(err.to_string()))?;
            let done = crate::process::Invocation::shell(&expanded, &operands)
                .run(RUNTIME_COMMAND_TIMEOUT)
                .map_err(|err| NotifyError(err.to_string()))?;
            if done.success {
                Ok(DeliveryOutcome::Delivered)
            } else {
                Err(NotifyError(done.stderr))
            }
        }
        Notify::Connector(target) => {
            let company = company.ok_or_else(|| {
                NotifyError("company connector ports are unavailable for runner.notify".into())
            })?;
            let text = format_connector_message(alert);
            company
                .send_operator_alert(home, env, &target, &text, now)
                .map_err(|err| NotifyError(err.0))?;
            Ok(DeliveryOutcome::Delivered)
        }
    }
}

/// Fire-and-log runner anomaly notification for unattended failures.
pub fn notify(
    home: &Home,
    config: &Configuration,
    env: &Env,
    company: Option<&dyn CompanyPorts>,
    reference: &str,
    deep_link: Option<&str>,
    now: Timestamp,
) {
    let alert = OperatorAlert::Anomaly {
        reference: reference.to_owned(),
        deep_link: deep_link.map(str::to_owned),
    };
    match deliver(home, config, env, company, &alert, now) {
        Ok(DeliveryOutcome::Delivered) => {
            tracing::info!(event = "anomaly_notified", reference);
        }
        Ok(DeliveryOutcome::Unconfigured) => {
            tracing::info!(
                event = "anomaly_not_notified",
                reference,
                "runtime notification is unsupported; configure runner.notify"
            );
        }
        Err(error) => {
            tracing::warn!(event = "anomaly_notification_failed", reference, error = %error);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use instrukt_core::config::{
        Admitted, AgentSelection, Configuration, ConnectorNotify, Env, GLOBAL_SCHEMA_VERSION,
    };
    use instrukt_core::fsx;
    use instrukt_core::home::Home;
    use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
    use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
    use instrukt_runtime::{
        Conversation, DeliveryRealization, DispatchError, ExecutionRootMode, ExecutionRootStatus,
        ProviderSnapshot, RuntimeAdapter, RuntimeError, RuntimeStart, SelectionOperation,
        SendEvidence, Thread,
    };
    use jiff::Timestamp;

    use super::{
        DeliveryOutcome, OperatorAlert, best_effort_thread_link, deliver, format_connector_message,
        shell_operands,
    };
    use crate::interfaces::{
        CompanyError, CompanyPorts, CompanyStart, CompanySupervision, ConversationConsumerContext,
        ProposalSource, ProposalStoreCondition, UnestablishedProposal,
    };
    use crate::standing::BindingHome;

    struct RecordingCompany {
        sent: Mutex<Vec<(ConnectorNotify, String)>>,
        fail: Option<String>,
    }

    impl CompanyPorts for RecordingCompany {
        fn demand(&self, _: &Admitted) -> bool {
            false
        }
        fn start(&self, _: CompanyStart<'_>) -> Result<Box<dyn CompanySupervision>, CompanyError> {
            Err(CompanyError("unused in test".into()))
        }
        fn conversation_handler(
            &self,
            _: ConversationConsumerContext,
        ) -> Result<Arc<dyn crate::consumers::KeyedHandler>, CompanyError> {
            Err(CompanyError("unused in test".into()))
        }
        fn status(&self, _: &Home, _: Timestamp) -> Result<serde_json::Value, CompanyError> {
            Ok(serde_json::json!({}))
        }
        fn admitted_proposal(
            &self,
            _: &Home,
            _: &Path,
            _: &instrukt_core::ids::CommitSha,
            _: ProposalSource,
        ) -> Result<bool, CompanyError> {
            Ok(false)
        }
        fn unestablished_proposals(
            &self,
            _: &Home,
            _: &Path,
        ) -> Result<Vec<UnestablishedProposal>, CompanyError> {
            Ok(Vec::new())
        }
        fn proposal_store(
            &self,
            _: &Home,
            _: &Path,
        ) -> Result<ProposalStoreCondition, CompanyError> {
            Ok(ProposalStoreCondition::Usable)
        }
        fn send_operator_alert(
            &self,
            _: &Home,
            _: &Env,
            target: &ConnectorNotify,
            text: &str,
            _: Timestamp,
        ) -> Result<(), CompanyError> {
            if let Some(err) = &self.fail {
                return Err(CompanyError(err.clone()));
            }
            self.sent
                .lock()
                .unwrap()
                .push((target.clone(), text.to_owned()));
            Ok(())
        }
    }

    struct LinkStubAdapter {
        link_result: Result<Option<String>, RuntimeError>,
    }

    impl CallerIdentityLookup for LinkStubAdapter {
        fn caller_variables(&self) -> &'static [&'static str] {
            &[]
        }
        fn lookup_caller(&self, _: &Env) -> Option<CallerIdentity> {
            None
        }
    }

    impl RuntimeAdapter for LinkStubAdapter {
        fn runtime_name(&self) -> &'static str {
            "t3"
        }
        fn provider_snapshot(&self, _: &Home) -> Result<ProviderSnapshot, RuntimeError> {
            unreachable!()
        }
        fn selection_realization(&self, _: SelectionOperation) -> String {
            unreachable!()
        }
        fn native_selection(&self, _: &AgentSelection) -> AgentSelection {
            unreachable!()
        }
        fn launch_scope(&self, _: &Home) -> String {
            unreachable!()
        }
        fn resolve_launch(
            &self,
            _: &RuntimeStart,
            _: Option<&SessionRef>,
        ) -> Result<RuntimeStart, RuntimeError> {
            unreachable!()
        }
        fn accepted_start(&self, _: &RuntimeStart) -> Result<bool, RuntimeError> {
            unreachable!()
        }
        fn create_thread(
            &self,
            _: &RuntimeStart,
            _: &[instrukt_runtime::TurnFile],
        ) -> Result<SessionRef, RuntimeError> {
            unreachable!()
        }
        fn verify_start(&self, _: &RuntimeStart, _: &Thread) -> Result<(), RuntimeError> {
            unreachable!()
        }
        fn verify_placement(&self, _: &RuntimeStart, _: &Thread) -> Result<(), RuntimeError> {
            unreachable!()
        }
        fn verify_thread_project(
            &self,
            _: &Path,
            _: &Thread,
            _: Option<&str>,
        ) -> Result<(), RuntimeError> {
            unreachable!()
        }
        fn execution_root(
            &self,
            _: &Path,
            _: ExecutionRootMode,
        ) -> Result<ExecutionRootStatus, RuntimeError> {
            unreachable!()
        }
        fn delivery_realization(&self) -> DeliveryRealization {
            unreachable!()
        }
        fn supports(&self, _: instrukt_runtime::Capability) -> bool {
            false
        }
        fn observe_send(
            &self,
            _: &SessionRef,
            _: &str,
            _: Option<&str>,
        ) -> Result<SendEvidence, RuntimeError> {
            unreachable!()
        }
        fn list(&self, _: &Path) -> Result<Vec<Thread>, RuntimeError> {
            unreachable!()
        }
        fn dispatch_send(
            &self,
            _: &SessionRef,
            _: &str,
            _: &str,
            _: &[instrukt_runtime::TurnFile],
            _: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
        ) -> Result<(), DispatchError> {
            unreachable!()
        }
        fn send(&self, _: &SessionRef, _: &str) -> Result<(), RuntimeError> {
            unreachable!()
        }
        fn read_state(&self, _: &SessionRef) -> Result<Thread, RuntimeError> {
            unreachable!()
        }
        fn read_conversation(&self, _: &SessionRef) -> Result<Conversation, RuntimeError> {
            unreachable!()
        }
        fn thread_link(&self, _: &SessionRef) -> Result<Option<String>, RuntimeError> {
            match &self.link_result {
                Ok(link) => Ok(link.clone()),
                Err(_) => Err(RuntimeError::Failed {
                    runtime: "t3".into(),
                    operation: "show".into(),
                    detail: "t3 unreachable".into(),
                }),
            }
        }
    }

    fn config_with(body: &str) -> (tempfile::TempDir, Home, Configuration) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let yaml = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n{body}");
        fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
        let config = Configuration::load_global(&home).unwrap();
        (dir, home, config)
    }

    fn sample_standing_alert() -> OperatorAlert {
        OperatorAlert::StandingWait {
            session: SessionRef::parse("t3:s1").unwrap(),
            role: RoleName::parse("installation-inspector").unwrap(),
            home: BindingHome::Platform,
            summary: "Upgrade required".into(),
            deep_link: Some("https://example.test/threads/s1".into()),
        }
    }

    #[test]
    fn format_connector_message_renders_standing_wait_with_sanitized_summary() {
        let alert = OperatorAlert::StandingWait {
            session: SessionRef::parse("t3:s1").unwrap(),
            role: RoleName::parse("sdlc-coordinator").unwrap(),
            home: BindingHome::Project(ProjectSlug::parse("demo").unwrap()),
            summary: "Check status & review\nline2".into(),
            deep_link: Some("https://example.test/threads/s1".into()),
        };
        insta::assert_snapshot!(format_connector_message(&alert), @"
        Instrukt operator attention needed (sdlc-coordinator · project:demo)
        Check status & review line2
        Ref: t3:s1
        Link: https://example.test/threads/s1
        ");
    }

    #[test]
    fn format_connector_message_drops_unsafe_deep_link_on_anomaly() {
        let unsafe_link = OperatorAlert::Anomaly {
            reference: "t3:s2".into(),
            deep_link: Some("javascript:alert(1)".into()),
        };
        insta::assert_snapshot!(format_connector_message(&unsafe_link), @"
        Instrukt anomaly alert
        Ref: t3:s2
        ");
    }

    #[test]
    fn deliver_returns_unconfigured_when_notify_is_off() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home, cfg) = config_with("runner:\n  notify: 'off'\n");
        assert_eq!(
            deliver(
                &home,
                &cfg,
                &Env::default(),
                None,
                &sample_standing_alert(),
                now
            )
            .unwrap(),
            DeliveryOutcome::Unconfigured
        );
    }

    #[test]
    fn deliver_sends_formatted_alert_through_company_connector() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home, cfg) = config_with(
            "runner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
        );
        let company = RecordingCompany {
            sent: Mutex::new(Vec::new()),
            fail: None,
        };
        assert_eq!(
            deliver(
                &home,
                &cfg,
                &Env::default(),
                Some(&company),
                &sample_standing_alert(),
                now
            )
            .unwrap(),
            DeliveryOutcome::Delivered
        );
        let sent = company.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].0,
            ConnectorNotify {
                company: ProjectSlug::parse("acme").unwrap(),
                connector: ProjectSlug::parse("slack").unwrap(),
                target: "operator@example.test".into(),
            }
        );
        insta::assert_snapshot!(sent[0].1, @"
        Instrukt operator attention needed (installation-inspector · platform)
        Upgrade required
        Ref: t3:s1
        Link: https://example.test/threads/s1
        ");
    }

    #[test]
    fn deliver_returns_error_when_company_connector_fails() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home, cfg) = config_with(
            "runner:\n  notify:\n    company: acme\n    connector: slack\n    target: operator@example.test\n",
        );
        let failing = RecordingCompany {
            sent: Mutex::new(Vec::new()),
            fail: Some("slack ratelimited".into()),
        };
        assert!(
            deliver(
                &home,
                &cfg,
                &Env::default(),
                Some(&failing),
                &sample_standing_alert(),
                now
            )
            .is_err()
        );
    }

    #[test]
    fn shell_operands_include_reference_and_http_link_without_summary() {
        let alert = OperatorAlert::StandingWait {
            session: SessionRef::parse("t3:s1").unwrap(),
            role: RoleName::parse("sdlc-coordinator").unwrap(),
            home: BindingHome::Project(ProjectSlug::parse("demo").unwrap()),
            summary: "$(touch pwned) summary never passed to shell".into(),
            deep_link: Some("https://example.test/threads/s1".into()),
        };
        assert_eq!(
            shell_operands(&alert),
            vec!["t3:s1", "https://example.test/threads/s1"]
        );
    }

    #[test]
    fn a_computer_request_passes_only_its_reference_to_the_shell() {
        let reference = String::from("computer:local");
        let alert = OperatorAlert::Explicit {
            reference: reference.clone(),
            role: None,
            home: None,
            summary: "Review backup".into(),
            deep_link: None,
        };
        assert_eq!(shell_operands(&alert), vec![reference]);
    }
    #[test]
    fn shell_operands_omit_unsafe_deep_link() {
        let alert = OperatorAlert::Anomaly {
            reference: "t3:s2".into(),
            deep_link: Some("javascript:alert(1)".into()),
        };
        assert_eq!(shell_operands(&alert), vec!["t3:s2"]);
    }

    #[test]
    fn best_effort_thread_link_returns_runtime_link() {
        let session = SessionRef::parse("t3:s1").unwrap();
        let adapter = LinkStubAdapter {
            link_result: Ok(Some("https://example.test/threads/s1".into())),
        };
        assert_eq!(
            best_effort_thread_link(&adapter, &session).as_deref(),
            Some("https://example.test/threads/s1")
        );
    }

    #[test]
    fn best_effort_thread_link_returns_none_on_runtime_error() {
        let session = SessionRef::parse("t3:s1").unwrap();
        let adapter = LinkStubAdapter {
            link_result: Err(RuntimeError::Failed {
                runtime: "t3".into(),
                operation: "show".into(),
                detail: "unreachable".into(),
            }),
        };
        assert_eq!(best_effort_thread_link(&adapter, &session), None);
    }
}
