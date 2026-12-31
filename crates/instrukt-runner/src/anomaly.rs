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

use instrukt_core::config::{Configuration, Env, HomeOwner, Notify, home_owner};
use instrukt_core::home::Home;
use instrukt_core::ids::{RoleName, SessionRef};
use jiff::Timestamp;

use crate::events::{EmissionContext, EventHomeOwner, OperatorAnomalyReported};
use crate::interfaces::CompanyPorts;
use crate::runtime::RuntimeAdapter;
use crate::sessions::RUNTIME_COMMAND_TIMEOUT;
use crate::standing::BindingHome;
use crate::state::RunnerState;
use crate::transport::EventScope;

/// Maximum length in Unicode scalar values for a connector alert summary line.
pub const MAX_SUMMARY_CHARS: usize = 240;

/// Maximum length in Unicode scalar values for a sanitized originating runtime
/// computer name rendered in connector alerts.
pub const MAX_COMPUTER_NAME_CHARS: usize = 64;

/// Maximum length in Unicode scalar values for an unattended anomaly reference
/// carried over cluster alert routing.
pub const MAX_ANOMALY_REFERENCE_CHARS: usize = 512;

/// Originating computer attribution for an alert routed across the cluster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginComputer {
    pub id: String,
    pub name: Option<String>,
}

impl OriginComputer {
    pub fn new(id: impl Into<String>, name: Option<&str>) -> Self {
        Self {
            id: id.into(),
            name: name.and_then(sanitize_computer_name),
        }
    }
}

/// Sanitize a runtime-supplied computer display name for connector attribution:
/// collapse control characters, trim, and bound length.
pub(crate) fn sanitize_computer_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(MAX_COMPUTER_NAME_CHARS).collect())
}

/// Validate a bounded, single-line unattended anomaly reference.
pub(crate) fn validate_anomaly_reference(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("anomaly reference must not be empty");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("anomaly reference must be a single line without control characters");
    }
    if trimmed.chars().count() > MAX_ANOMALY_REFERENCE_CHARS {
        return Err("anomaly reference exceeds maximum length");
    }
    Ok(trimmed.to_owned())
}

/// Whether this computer should publish its operator alerts to the shared
/// cluster stream (`INSTRUKT_EVENTS`) for home-computer delivery: true only on
/// an operator non-guest designated build computer (`runner.build_computer:
/// true`) with a configured cluster NATS endpoint and `runner.notify` left at
/// its unset default (neither `'off'` nor a local command/connector route).
pub(crate) fn should_route_alerts_to_cluster(home: &Home, config: &Configuration) -> bool {
    let is_build = config.runner_build_computer().unwrap_or(false);
    let unset_notify = matches!(config.runner_notify(), Ok(Notify::RuntimeDefault));
    let has_cluster = config
        .nats_declaration()
        .ok()
        .flatten()
        .and_then(|decl| decl.cluster_url)
        .is_some();
    let is_operator_non_guest = !config.installation_guest().unwrap_or(true)
        && matches!(home_owner(home), Ok(HomeOwner::Operator));
    is_build && unset_notify && has_cluster && is_operator_non_guest
}

/// Publication scope for operator alerts emitted on this computer.
pub(crate) fn alert_publication_scope(home: &Home, config: &Configuration) -> EventScope {
    if should_route_alerts_to_cluster(home, config) {
        EventScope::Cluster
    } else {
        EventScope::Local
    }
}

/// Whether this computer may deliver foreign operator alerts received from the
/// cluster stream: true only on an operator non-guest, non-build,
/// non-receive-only home computer with a configured cluster NATS endpoint and
/// an explicit `runner.notify` route.
pub(crate) fn can_deliver_remote_alerts(home: &Home, config: &Configuration) -> bool {
    let not_build = !config.runner_build_computer().unwrap_or(true);
    let not_receive_only = !config.receives_only(home);
    let is_operator_non_guest = !config.installation_guest().unwrap_or(true)
        && matches!(home_owner(home), Ok(HomeOwner::Operator));
    let has_cluster = config
        .nats_declaration()
        .ok()
        .flatten()
        .and_then(|decl| decl.cluster_url)
        .is_some();
    let has_explicit_notify = matches!(
        config.runner_notify(),
        Ok(Notify::Command(_) | Notify::Connector(_))
    );
    not_build && not_receive_only && is_operator_non_guest && has_cluster && has_explicit_notify
}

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
pub(crate) fn format_connector_message(
    alert: &OperatorAlert,
    origin: Option<&OriginComputer>,
) -> String {
    let mut lines = Vec::with_capacity(5);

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
    if let Some(origin) = origin {
        match &origin.name {
            Some(name) => lines.push(format!("Computer: {name} ({})", origin.id)),
            None => lines.push(format!("Computer: {}", origin.id)),
        }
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

/// Free text is for connector delivery only. For alerts originating on another
/// computer, prefixes the reference operand with `computer:<id> ` when the
/// reference does not already carry that computer identity.
fn shell_operands(alert: &OperatorAlert, origin: Option<&OriginComputer>) -> Vec<String> {
    let (reference, link) = reference_and_link(alert);
    let reference = match origin {
        Some(origin) if !reference.contains(&origin.id) => {
            format!("computer:{} {reference}", origin.id)
        }
        _ => reference,
    };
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
    deliver_with_origin(home, config, env, company, alert, None, now)
}

/// Deliver `alert` via global `runner.notify`, attributing `origin` in
/// connector messages and shell-command references when the alert originated
/// on another computer.
pub(crate) fn deliver_with_origin(
    home: &Home,
    config: &Configuration,
    env: &Env,
    company: Option<&dyn CompanyPorts>,
    alert: &OperatorAlert,
    origin: Option<&OriginComputer>,
    now: Timestamp,
) -> Result<DeliveryOutcome, NotifyError> {
    match config
        .runner_notify()
        .map_err(|err| NotifyError(err.to_string()))?
    {
        Notify::Off | Notify::RuntimeDefault => Ok(DeliveryOutcome::Unconfigured),
        Notify::Command(command) => {
            let owned = shell_operands(alert, origin);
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
            let text = format_connector_message(alert, origin);
            company
                .send_operator_alert(home, env, &target, &text, now)
                .map_err(|err| NotifyError(err.0))?;
            Ok(DeliveryOutcome::Delivered)
        }
    }
}

/// Fire-and-log runner anomaly notification for unattended failures.
///
/// On a designated build computer without its own `runner.notify` route and
/// with a configured cluster NATS endpoint, records a cluster-scoped
/// `runner.operator_anomaly_reported` occurrence and announces it so the home
/// computer's retained `operator-alert` consumer delivers it.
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
            if should_route_alerts_to_cluster(home, config) {
                route_anomaly_to_cluster(home, reference, deep_link, now);
            } else {
                tracing::info!(
                    event = "anomaly_not_notified",
                    reference,
                    "runtime notification is unsupported; configure runner.notify"
                );
            }
        }
        Err(error) => {
            tracing::warn!(event = "anomaly_notification_failed", reference, error = %error);
        }
    }
}

fn route_anomaly_to_cluster(home: &Home, reference: &str, deep_link: Option<&str>, now: Timestamp) {
    let sanitized_reference = match validate_anomaly_reference(reference) {
        Ok(valid) => valid,
        Err(reason) => {
            tracing::warn!(
                event = "anomaly_cluster_route_rejected",
                reason,
                "unattended anomaly reference did not meet bounded single-line contract"
            );
            return;
        }
    };
    let source = match instrukt_core::machine::machine_id(home) {
        Ok(id) => id.to_string(),
        Err(error) => {
            tracing::warn!(
                event = "anomaly_cluster_route_failed",
                reference = %sanitized_reference,
                %error,
                "cannot read machine identity to route anomaly to cluster"
            );
            return;
        }
    };
    let fact = OperatorAnomalyReported {
        reference: sanitized_reference.clone(),
        deep_link: deep_link.and_then(validated_http_link),
        computer_name: None,
    };
    let context = EmissionContext {
        source,
        time: now,
        project_owner: EventHomeOwner::None,
        caller_session: None,
    };
    let envelope = match fact.envelope(&context) {
        Ok(envelope) => envelope,
        Err(error) => {
            tracing::warn!(
                event = "anomaly_cluster_route_failed",
                reference = %sanitized_reference,
                %error,
                "cannot build cluster anomaly envelope"
            );
            return;
        }
    };
    let state = RunnerState::new(home);
    match crate::event_log::record(&state, &envelope, EventScope::Cluster, now) {
        Ok(()) => {
            crate::transport::announce(home, now);
            tracing::info!(event = "anomaly_routed_to_cluster", reference = %sanitized_reference);
        }
        Err(error) => {
            tracing::warn!(
                event = "anomaly_cluster_route_failed",
                reference = %sanitized_reference,
                %error,
                "cannot record cluster anomaly occurrence"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use instrukt_core::config::{
        AgentSelection, Configuration, ConnectorNotify, Env, GLOBAL_SCHEMA_VERSION,
    };
    use instrukt_core::fsx;
    use instrukt_core::home::Home;
    use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
    use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
    use instrukt_runtime::{
        DeliveryRealization, DispatchError, ExecutionRootMode, ExecutionRootStatus,
        ProviderSnapshot, RuntimeAdapter, RuntimeError, RuntimeStart, SelectionOperation,
        SendEvidence, Thread,
    };
    use jiff::Timestamp;

    use super::{
        DeliveryOutcome, OperatorAlert, best_effort_thread_link, deliver, format_connector_message,
        shell_operands,
    };
    use crate::standing::BindingHome;
    use crate::test_doubles::FakeCompanyPorts;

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
        insta::assert_snapshot!(format_connector_message(&alert, None), @"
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
        insta::assert_snapshot!(format_connector_message(&unsafe_link, None), @"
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
        let company = FakeCompanyPorts::new();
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
        let sent = company.sent_alerts();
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
        let failing = FakeCompanyPorts::new().with_failing_alert("slack ratelimited");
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
            shell_operands(&alert, None),
            vec!["t3:s1", "https://example.test/threads/s1"]
        );
        let origin = super::OriginComputer::new("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", Some("Build"));
        assert_eq!(
            shell_operands(&alert, Some(&origin)),
            vec![
                "computer:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb t3:s1",
                "https://example.test/threads/s1"
            ]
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
        assert_eq!(shell_operands(&alert, None), vec![reference]);
        let origin = super::OriginComputer::new("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", Some("Build"));
        let already_attributed = OperatorAlert::Explicit {
            reference: "computer:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            role: None,
            home: None,
            summary: "Review backup".into(),
            deep_link: None,
        };
        assert_eq!(
            shell_operands(&already_attributed, Some(&origin)),
            vec!["computer:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"]
        );
        let remote_session_request = OperatorAlert::Explicit {
            reference: "t3:s9".into(),
            role: None,
            home: None,
            summary: "$(touch pwned)".into(),
            deep_link: Some("https://example.test/threads/s9".into()),
        };
        assert_eq!(
            shell_operands(&remote_session_request, Some(&origin)),
            vec![
                "computer:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb t3:s9",
                "https://example.test/threads/s9"
            ]
        );
    }
    #[test]
    fn shell_operands_omit_unsafe_deep_link() {
        let alert = OperatorAlert::Anomaly {
            reference: "t3:s2".into(),
            deep_link: Some("javascript:alert(1)".into()),
        };
        assert_eq!(shell_operands(&alert, None), vec!["t3:s2"]);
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

    #[test]
    fn cluster_alert_routing_predicate_requires_build_computer_unset_notify_cluster_and_operator_home()
     {
        let cluster = "nats:\n  local:\n    url: nats://127.0.0.1:4222\n  cluster:\n    url: nats://127.0.0.1:4223\n  seed: ${INSTRUKT_NATS_SEED}\n";
        let (_d1, h1, c1) = config_with(&format!("{cluster}runner:\n  build_computer: true\n"));
        assert!(super::should_route_alerts_to_cluster(&h1, &c1));
        assert!(!super::can_deliver_remote_alerts(&h1, &c1));

        let (_d2, h2, c2) = config_with(&format!(
            "{cluster}runner:\n  build_computer: true\n  notify: 'off'\n"
        ));
        assert!(!super::should_route_alerts_to_cluster(&h2, &c2));

        let (_d3, h3, c3) = config_with(&format!(
            "{cluster}runner:\n  build_computer: true\n  notify: 'echo'\n"
        ));
        assert!(!super::should_route_alerts_to_cluster(&h3, &c3));

        let (_d4, h4, c4) = config_with("runner:\n  build_computer: true\n");
        assert!(!super::should_route_alerts_to_cluster(&h4, &c4));

        let (_d5, h5, c5) = config_with(&format!(
            "{cluster}runner:\n  build_computer: false\n  notify: 'echo'\n"
        ));
        assert!(!super::should_route_alerts_to_cluster(&h5, &c5));
        assert!(super::can_deliver_remote_alerts(&h5, &c5));
    }

    #[test]
    fn notify_on_build_computer_records_cluster_anomaly_event() {
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let (_dir, home, cfg) = config_with(
            "nats:\n  local:\n    url: nats://127.0.0.1:4222\n  cluster:\n    url: nats://127.0.0.1:4223\n  seed: ${INSTRUKT_NATS_SEED}\nrunner:\n  build_computer: true\n",
        );
        super::notify(
            &home,
            &cfg,
            &Env::default(),
            None,
            "self-update:failed:install:0.2.0",
            None,
            now,
        );
        let log = crate::event_log::DbEventLog::new(crate::state::RunnerState::new(&home), now);
        let pending = log.unconfirmed().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].scope, crate::transport::EventScope::Cluster);
        assert_eq!(
            pending[0].envelope.event_type,
            crate::events::OperatorAnomalyReported::EVENT_TYPE
        );
        assert_eq!(
            pending[0].envelope.data["reference"],
            "self-update:failed:install:0.2.0"
        );
    }
}
