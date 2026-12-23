//! Company ports exposed to the runner.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use instrukt_connector::{
    CallMode, Declaration, IngressHttpRequest, IngressOutcome, IngressRoute, IngressSecrets,
    IngressVerifyError, Kind, RequestContext, Rule, TargetKind, TargetSpec,
};
use instrukt_core::config::{
    Admitted, ConnectorNotify, ConversationRouteIdentity, Env, SecretSource, resolve_secret_from,
};
use instrukt_core::home::Home;
use instrukt_runner::consumers::KeyedHandler;
use instrukt_runner::interfaces::{
    AcceptedConversationSubmission, CompanyError, CompanyPorts, CompanyStart, CompanySupervision,
    ConversationConsumerContext, ConversationHttpRequest, ConversationIngressRequest,
    ConversationIntake, ConversationIntakeError, ConversationVerifyOutcome,
};
use jiff::Timestamp;

use crate::connector_host::Connectors;

use super::_binding::{current_push_registration, validate_incoming_context};
use super::_ephemeral::EphemeralTracker;
use super::_handler::{ConversationHandler, HandlerArgs};
use super::_intake::{InboundConversationMessage, admitted_demand, encode_incoming, message_id};
use super::_status::status_at;
use super::_store::{prune_removed_connectors, prune_settled_turns};
use super::_transcribe::OpenAiTranscriber;

struct HostedState {
    connectors: Arc<dyn Connectors>,
    ephemeral: Arc<EphemeralTracker>,
    gate: instrukt_outside::Gate,
    website_hub: Arc<crate::website_chat::WebsiteChatHub>,
    visitor_verification: Option<Arc<dyn crate::website_chat::VisitorVerification>>,
}

/// The company's ports as the runner hosts it: built by the CLI with its
/// registry's connector builders, it builds the kinds when the runner starts
/// hosting and shares the connector directory, outside gate, and ephemeral
/// tracker between the connector host and the keyed conversation consumer
/// handler.
pub struct Ports {
    builders: Vec<crate::RegisteredKind>,
    meter: instrukt_outside::CallMeter,
    hosted: Mutex<Option<HostedState>>,
    extra_smtp_root_ca_der: Option<Arc<Vec<u8>>>,
}

/// Standalone provider-neutral conversation ingress port built from registered
/// kinds and the process meter, independent of `Ports.hosted` so `webhooks serve`
/// and `instrukt run` relay responders share the exact same verification and
/// local acceptance implementation.
pub struct CompanyConversationIntake {
    builders: Vec<crate::RegisteredKind>,
    env: Env,
    meter: instrukt_outside::CallMeter,
    gate: instrukt_outside::Gate,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    kinds: Mutex<BTreeMap<String, Arc<dyn Kind>>>,
}

impl CompanyConversationIntake {
    pub fn new(
        builders: Vec<crate::RegisteredKind>,
        env: Env,
        meter: instrukt_outside::CallMeter,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> Self {
        let gate = instrukt_outside::Gate::new(
            Arc::clone(&clock),
            Arc::new(std::time::Instant::now),
            instrukt_outside::Report::log(),
        );
        Self {
            builders,
            env,
            meter,
            gate,
            clock,
            kinds: Mutex::new(BTreeMap::new()),
        }
    }

    fn declaration_for(&self, key: &str) -> Result<&'static Declaration, ConversationIntakeError> {
        self.builders
            .iter()
            .find(|entry| entry.declaration.key == key && entry.declaration.transport.is_push())
            .map(|entry| entry.declaration)
            .ok_or_else(|| {
                ConversationIntakeError::Conflict(format!("unknown push connector kind `{key}`"))
            })
    }

    fn kind_for(&self, key: &str) -> Result<Arc<dyn Kind>, ConversationIntakeError> {
        {
            let guard = self.kinds.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(existing) = guard.get(key) {
                return Ok(Arc::clone(existing));
            }
        }
        let entry = self
            .builders
            .iter()
            .find(|entry| entry.declaration.key == key && entry.declaration.transport.is_push())
            .ok_or_else(|| {
                ConversationIntakeError::Conflict(format!("unknown push connector kind `{key}`"))
            })?;
        let lookup = |name: &str| self.env.get(name).map(str::to_owned);
        let caller = format!("ingress.{}", entry.declaration.key);
        let built: Arc<dyn Kind> = Arc::from(
            (entry.build)(crate::KindBuildContext {
                home: None,
                env: &lookup,
                gate: self.gate.clone(),
                meter: self.meter.clone(),
                caller: &caller,
                mode: CallMode::LongLived,
                clock: Arc::clone(&self.clock),
                website_hub: None,
                visitor_verification: None,
            })
            .map_err(|err| ConversationIntakeError::Unavailable(err.cause))?,
        );
        let mut guard = self.kinds.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Arc::clone(
            guard.entry(key.to_owned()).or_insert_with(|| built),
        ))
    }
}

/// Resolve ONLY the narrow `verification_secrets` fields declared by `decl`
/// from the matching committed company connector and `SecretSource::Company`.
/// Never resolves posting credentials (`access_token`, etc.).
fn resolve_verification_secrets(
    home: &Home,
    route: &instrukt_core::config::ConversationRoute,
    decl: &'static Declaration,
) -> Result<IngressSecrets, ConversationIntakeError> {
    let required_fields = decl.transport.verification_secrets();
    if required_fields.is_empty() {
        return Ok(IngressSecrets::default());
    }
    if route.is_remote() {
        return Err(ConversationIntakeError::Conflict(format!(
            "push connector kind `{}` requires local ingress for company verification secrets",
            route.kind
        )));
    }
    let loaded = Admitted::load(home)
        .map_err(|err| ConversationIntakeError::Unavailable(err.to_string()))?;
    let company = loaded.generation.company(&route.company).ok_or_else(|| {
        ConversationIntakeError::Conflict(format!(
            "company `{}` is not admitted on ingress",
            route.company
        ))
    })?;
    let declared = company
        .connectors
        .iter()
        .find(|c| c.key == route.connector.as_str())
        .ok_or_else(|| {
            ConversationIntakeError::Conflict(format!(
                "company `{}` has no admitted connector `{}`",
                route.company, route.connector
            ))
        })?;
    if declared.kind != route.kind {
        return Err(ConversationIntakeError::Conflict(format!(
            "company `{}` connector `{}` has kind `{}`, not `{}`",
            route.company, route.connector, declared.kind, route.kind
        )));
    }
    let expected_reg = route.canonical_registration();
    let live_reg =
        current_push_registration(&loaded.generation, &route.company, route.connector.as_str())
            .map_err(|err| ConversationIntakeError::Conflict(err.to_string()))?;
    if live_reg.as_deref() != Some(expected_reg.as_str()) {
        return Err(ConversationIntakeError::Conflict(format!(
            "route `{}` registration does not match admitted connector registration",
            route.route
        )));
    }

    let source = SecretSource::Company(route.company.clone());
    let mut resolved = BTreeMap::new();
    for &field_name in required_fields {
        let is_required = decl
            .fields
            .iter()
            .find(|f| f.name == field_name)
            .is_some_and(|f| matches!(f.rule, Rule::SecretReference { required: true, .. }));
        match declared.entry.get(field_name).and_then(|v| v.as_str()) {
            Some(secret_ref) => {
                let value = resolve_secret_from(home, &source, secret_ref).map_err(|err| {
                    ConversationIntakeError::Unavailable(format!(
                        "company `{}` connector `{}` verification secret `{field_name}` unavailable: {err}",
                        route.company, route.connector
                    ))
                })?;
                resolved.insert(field_name.to_owned(), value);
            }
            None if is_required => {
                return Err(ConversationIntakeError::Conflict(format!(
                    "company `{}` connector `{}` is missing required verification secret `{field_name}`",
                    route.company, route.connector
                )));
            }
            None => {}
        }
    }
    Ok(IngressSecrets::new(resolved))
}

#[async_trait::async_trait]
impl ConversationIntake for CompanyConversationIntake {
    fn kind_supports_handshake(&self, kind: &str) -> bool {
        self.builders.iter().any(|entry| {
            entry.declaration.key == kind && entry.declaration.transport.supports_handshake()
        })
    }

    async fn verify_http(
        &self,
        request: ConversationIngressRequest<'_>,
    ) -> Result<ConversationVerifyOutcome, ConversationIntakeError> {
        let decl = self.declaration_for(&request.route.kind)?;
        let kind = self.kind_for(&request.route.kind)?;
        let remaining = request
            .deadline
            .saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(ConversationIntakeError::Unavailable(
                "ingress deadline expired before provider verification".into(),
            ));
        }
        let secrets = if decl.transport.verification_secrets().is_empty() {
            IngressSecrets::default()
        } else {
            let home = request.home.clone();
            let route = request.route.clone();
            tokio::time::timeout(
                remaining,
                tokio::task::spawn_blocking(move || {
                    resolve_verification_secrets(&home, &route, decl)
                }),
            )
            .await
            .map_err(|_| {
                ConversationIntakeError::Unavailable(
                    "verification secret resolution timed out".into(),
                )
            })?
            .map_err(|err| ConversationIntakeError::Unavailable(err.to_string()))??
        };

        let canonical = request.route.canonical_registration();
        let ingress_route = IngressRoute {
            kind: &request.route.kind,
            connector: request.route.connector.as_str(),
            registration: &request.route.registration,
            canonical_registration: &canonical,
        };
        let http = match request.http {
            ConversationHttpRequest::Handshake { query } => IngressHttpRequest::Handshake { query },
            ConversationHttpRequest::Delivery { headers, body } => {
                IngressHttpRequest::Delivery { headers, body }
            }
        };
        let remaining = request
            .deadline
            .saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(ConversationIntakeError::Unavailable(
                "ingress deadline expired before provider verification".into(),
            ));
        }
        let verified = tokio::time::timeout(
            remaining,
            kind.verify_ingress(ingress_route, &secrets, http),
        )
        .await
        .map_err(|_| {
            ConversationIntakeError::Unavailable("provider verification timed out".into())
        })?;

        match verified {
            Ok(IngressOutcome::Challenge(challenge)) => {
                Ok(ConversationVerifyOutcome::Challenge(challenge))
            }
            Ok(IngressOutcome::Ignored) => Ok(ConversationVerifyOutcome::Ignored),
            Ok(IngressOutcome::Messages(messages)) if messages.is_empty() => {
                Ok(ConversationVerifyOutcome::Ignored)
            }
            Ok(IngressOutcome::Messages(messages)) => {
                let mut submissions = Vec::with_capacity(messages.len());
                for incoming in messages {
                    let (msg_id, payload) =
                        encode_incoming(request.route.company.as_str(), incoming)
                            .map_err(|err| ConversationIntakeError::Malformed(err.cause))?;
                    submissions.push(AcceptedConversationSubmission { msg_id, payload });
                }
                Ok(ConversationVerifyOutcome::Messages(submissions))
            }
            Err(IngressVerifyError::Unauthorized(reason)) => {
                Err(ConversationIntakeError::Unauthorized(reason))
            }
            Err(IngressVerifyError::Malformed(reason)) => {
                Err(ConversationIntakeError::Malformed(reason))
            }
            Err(IngressVerifyError::Unavailable(err)) => {
                Err(ConversationIntakeError::Unavailable(err.cause))
            }
        }
    }

    fn validate_local_acceptance(
        &self,
        home: &Home,
        admitted: Option<&Admitted>,
        target: &ConversationRouteIdentity,
        msg_id: &str,
        payload: &[u8],
    ) -> Result<(), ConversationIntakeError> {
        let loaded;
        let current = match admitted {
            Some(existing) => existing,
            None => {
                loaded = Admitted::load(home)
                    .map_err(|err| ConversationIntakeError::Unavailable(err.to_string()))?
                    .generation;
                &loaded
            }
        };

        let admitted_route = current.conversation_route(&target.route).ok_or_else(|| {
            ConversationIntakeError::Conflict(format!("route `{}` is not admitted", target.route))
        })?;
        let expected_reg = target.canonical_registration();
        if admitted_route.identity() != *target {
            return Err(ConversationIntakeError::Conflict(format!(
                "route `{}` identity does not match admitted declaration",
                target.route
            )));
        }

        let live_reg =
            current_push_registration(current, &target.company, target.connector.as_str())
                .map_err(|err| ConversationIntakeError::Conflict(err.to_string()))?;
        if live_reg.as_deref() != Some(expected_reg.as_str()) {
            return Err(ConversationIntakeError::Conflict(format!(
                "route `{}` registration does not match current admitted connector registration",
                target.route
            )));
        }

        let wire: InboundConversationMessage = serde_json::from_slice(payload)
            .map_err(|err| ConversationIntakeError::Malformed(err.to_string()))?;
        if wire.company != target.company.as_str()
            || wire.incoming.connector != target.connector.as_str()
        {
            return Err(ConversationIntakeError::Conflict(format!(
                "submission company/connector does not match route `{}`",
                target.route
            )));
        }
        validate_incoming_context(&wire.incoming, Some(&expected_reg))
            .map_err(|err| ConversationIntakeError::Conflict(err.to_string()))?;
        let expected_msg_id = message_id(target.company.as_str(), &wire.incoming);
        if msg_id != expected_msg_id {
            return Err(ConversationIntakeError::Malformed(
                "submission msg_id does not match canonical message identity".into(),
            ));
        }
        Ok(())
    }
}

/// Build a standalone [`ConversationIntake`] port from registered connector
/// kinds and the process meter (independent of `Ports.hosted`).
pub fn conversation_intake(
    builders: Vec<crate::RegisteredKind>,
    env: Env,
    meter: instrukt_outside::CallMeter,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
) -> Arc<dyn ConversationIntake> {
    Arc::new(CompanyConversationIntake::new(builders, env, meter, clock))
}

impl Ports {
    pub fn new(builders: Vec<crate::RegisteredKind>, meter: instrukt_outside::CallMeter) -> Self {
        Self {
            builders,
            meter,
            hosted: Mutex::default(),
            extra_smtp_root_ca_der: None,
        }
    }

    /// Configures an extra root CA certificate (DER) for loopback TLS SMTP
    /// verification in tests exercising the hosted website and visitor paths.
    pub fn with_extra_smtp_root_ca_der(mut self, ca_der: Vec<u8>) -> Self {
        self.extra_smtp_root_ca_der = Some(Arc::new(ca_der));
        self
    }

    fn hosted(
        &self,
    ) -> Option<(
        Arc<dyn Connectors>,
        Arc<EphemeralTracker>,
        instrukt_outside::Gate,
    )> {
        self.hosted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|state| {
                (
                    Arc::clone(&state.connectors),
                    Arc::clone(&state.ephemeral),
                    state.gate.clone(),
                )
            })
    }
}

fn company_error(error: impl std::fmt::Display) -> CompanyError {
    CompanyError(error.to_string())
}

/// The outside-call caller an operator alert delivered through a company
/// connector is counted under.
const OPERATOR_ALERT_CALLER: &str = "runner.notify";

/// Deliver an operator alert directly through a company home's declared
/// connector outside any SQLite lock, reusing the hosted outside gate when
/// inside `instrukt run`.
fn send_operator_alert_with(
    kinds: super::_outbound::ConnectorKinds<'_>,
    hosted_gate: Option<instrukt_outside::Gate>,
    home: &Home,
    env: &Env,
    target: &ConnectorNotify,
    text: &str,
    now: Timestamp,
) -> Result<(), CompanyError> {
    let gate = hosted_gate.unwrap_or_else(|| {
        instrukt_outside::Gate::new(
            Arc::new(move || now),
            Arc::new(std::time::Instant::now),
            instrukt_outside::Report::to(|_| {}),
        )
    });
    let env_lookup = |name: &str| env.get(name).map(str::to_owned);
    let connector = super::_outbound::open_company_connector(
        home,
        &target.company,
        target.connector.as_str(),
        kinds,
        &env_lookup,
        OPERATOR_ALERT_CALLER,
        gate,
    )
    .map_err(company_error)?;
    let spec = TargetSpec::parse(&target.target).map_err(company_error)?;
    instrukt_outside::runtime::block_on(async {
        let resolved = connector
            .resolve_target(&spec)
            .await
            .map_err(company_error)?;
        match &resolved.kind {
            TargetKind::Direct { recipient } => connector
                .direct_message(recipient, text, RequestContext::default())
                .await
                .map(|_| ())
                .map_err(company_error),
            TargetKind::Channel => {
                let parts = super::_outbound::split(text, connector.limits().message_chars);
                for part in &parts {
                    connector
                        .answer(
                            &resolved.conversation,
                            part,
                            None,
                            RequestContext::default(),
                        )
                        .await
                        .map_err(company_error)?;
                }
                Ok(())
            }
        }
    })
    .map_err(company_error)?
}

/// Lightweight [`CompanyPorts`] handle shared with hosted connector workers
/// (`ConversationHandler` and `read_back`) so company-originated anomalies can
/// deliver via connector `runner.notify` sharing the live outside gate.
struct AlertPorts {
    builders: Vec<crate::RegisteredKind>,
    gate: instrukt_outside::Gate,
    meter: instrukt_outside::CallMeter,
}

impl CompanyPorts for AlertPorts {
    fn demand(&self, _: &Admitted) -> bool {
        false
    }
    fn start(&self, _: CompanyStart<'_>) -> Result<Box<dyn CompanySupervision>, CompanyError> {
        Err(CompanyError("hosting is not served by alert ports".into()))
    }
    fn conversation_handler(
        &self,
        _: ConversationConsumerContext,
    ) -> Result<Arc<dyn KeyedHandler>, CompanyError> {
        Err(CompanyError(
            "handlers are not served by alert ports".into(),
        ))
    }
    fn status(&self, _: &Home, _: Timestamp) -> Result<serde_json::Value, CompanyError> {
        Err(CompanyError("status is not served by alert ports".into()))
    }
    fn role_sessions(
        &self,
        _: &Home,
    ) -> Result<Vec<instrukt_runner::interfaces::RoleSession>, CompanyError> {
        Err(CompanyError(
            "conversation sessions are not served by alert ports".into(),
        ))
    }
    fn admitted_proposal(
        &self,
        _: &Home,
        _: &std::path::Path,
        _: &instrukt_core::ids::CommitSha,
        _: instrukt_runner::interfaces::ProposalSource,
    ) -> Result<bool, CompanyError> {
        Err(CompanyError(
            "proposal queries are not served by alert ports".into(),
        ))
    }
    fn unestablished_proposals(
        &self,
        _: &Home,
        _: &std::path::Path,
    ) -> Result<Vec<instrukt_runner::interfaces::UnestablishedProposal>, CompanyError> {
        Err(CompanyError(
            "proposal queries are not served by alert ports".into(),
        ))
    }
    fn proposal_store(
        &self,
        _: &Home,
        _: &std::path::Path,
    ) -> Result<instrukt_runner::interfaces::ProposalStoreCondition, CompanyError> {
        Err(CompanyError(
            "proposal queries are not served by alert ports".into(),
        ))
    }
    fn send_operator_alert(
        &self,
        home: &Home,
        env: &Env,
        target: &ConnectorNotify,
        text: &str,
        now: Timestamp,
    ) -> Result<(), CompanyError> {
        send_operator_alert_with(
            super::_outbound::ConnectorKinds {
                builders: &self.builders,
                meter: &self.meter,
            },
            Some(self.gate.clone()),
            home,
            env,
            target,
            text,
            now,
        )
    }
}

impl instrukt_runner::interfaces::CompanyPorts for Ports {
    fn history_scope(
        &self,
        home: &Home,
    ) -> Result<instrukt_runner::interfaces::HistoryScope, CompanyError> {
        super::_cold_history::scope(home).map_err(company_error)
    }

    fn cold_membership(
        &self,
        home: &Home,
    ) -> Result<Arc<dyn instrukt_runner::interfaces::ColdMembership>, CompanyError> {
        super::_cold_history::membership(home).map_err(company_error)
    }

    fn hosted_history_homes(
        &self,
        home: &Home,
    ) -> Result<Vec<instrukt_runner::interfaces::HostedHistoryHome>, CompanyError> {
        super::_cold_history::hosted(home).map_err(company_error)
    }

    fn admitted_proposal(
        &self,
        home: &Home,
        root: &std::path::Path,
        head: &instrukt_core::ids::CommitSha,
        source: instrukt_runner::interfaces::ProposalSource,
    ) -> Result<bool, CompanyError> {
        crate::proposals::admitted(home, root, head, source)
    }

    fn unestablished_proposals(
        &self,
        home: &Home,
        root: &std::path::Path,
    ) -> Result<Vec<instrukt_runner::interfaces::UnestablishedProposal>, CompanyError> {
        crate::proposals::unestablished(home, root)
    }

    fn proposal_store(
        &self,
        home: &Home,
        root: &std::path::Path,
    ) -> Result<instrukt_runner::interfaces::ProposalStoreCondition, CompanyError> {
        crate::proposals::condition(home, root)
    }

    fn send_sign_in_direct_message(
        &self,
        home: &Home,
        env: &Env,
        message: instrukt_runner::mcp::SignInDirectMessage<'_>,
        now: Timestamp,
    ) -> Result<(), CompanyError> {
        let hosted_gate = self.hosted().map(|(_, _, gate)| gate);
        let env_lookup = |name: &str| env.get(name).map(str::to_owned);
        super::_outbound::send_sign_in_direct_message(
            super::_outbound::SignInDirectMessageRequest {
                home,
                company: message.company,
                connector: message.connector,
                conversation: message.conversation,
                recipient: message.recipient,
                text: message.text,
                builders: &self.builders,
                env_lookup: &env_lookup,
                meter: &self.meter,
                gate: hosted_gate,
                now,
            },
        )
        .map_err(CompanyError)
    }

    fn role_sessions(
        &self,
        home: &Home,
    ) -> Result<Vec<instrukt_runner::interfaces::RoleSession>, CompanyError> {
        super::_store::role_sessions(&instrukt_runner::state::RunnerState::new(home))
            .map_err(company_error)
    }

    fn maintain_conversations(
        &self,
        home: &Home,
        _admitted: &Admitted,
        now: Timestamp,
    ) -> Result<(), CompanyError> {
        prune_settled_turns(home, now).map_err(company_error)?;
        prune_removed_connectors(home).map_err(company_error)?;
        crate::website_chat::prune_idle_conversations(home, now).map_err(company_error)?;
        Ok(())
    }

    fn sweep_email_responders(
        &self,
        home: &Home,
        env: &Env,
        admitted: &Admitted,
        screening: Option<&Arc<dyn instrukt_runner::interfaces::TextScreening>>,
        meter: &instrukt_outside::CallMeter,
        now: Timestamp,
    ) -> Result<(), CompanyError> {
        let deps = crate::email_responder::EmailResponderDeps::production(
            self.builders.clone(),
            screening.cloned(),
            Arc::new(move || now),
        );
        crate::email_responder::sweep_admitted(home, env, admitted, &deps, meter)
            .map_err(CompanyError)
    }

    fn demand(&self, admitted: &Admitted) -> bool {
        !admitted_demand(admitted).is_empty()
    }

    fn start(&self, start: CompanyStart<'_>) -> Result<Box<dyn CompanySupervision>, CompanyError> {
        // One outside gate per hosting: every client of a connector in this
        // process shares its waits.
        let gate = instrukt_outside::Gate::new(
            Arc::clone(&start.clock),
            Arc::new(std::time::Instant::now),
            instrukt_outside::Report::log(),
        );
        let website_hub = Arc::new(crate::website_chat::WebsiteChatHub::default());
        let visitor_verification: Option<Arc<dyn crate::website_chat::VisitorVerification>> =
            Some(Arc::new(super::_visitor::HelpdeskVisitorVerification::new(
                start.home.clone(),
                Arc::clone(&start.clock),
            )));
        let kinds = self
            .builders
            .iter()
            .map(|entry| {
                let lookup = |name: &str| start.env.get(name).map(str::to_owned);
                let caller = format!("connector.{}", entry.declaration.key);
                (entry.build)(crate::KindBuildContext {
                    home: Some(start.home),
                    env: &lookup,
                    gate: gate.clone(),
                    meter: self.meter.clone(),
                    caller: &caller,
                    mode: CallMode::LongLived,
                    clock: Arc::clone(&start.clock),
                    website_hub: Some(Arc::clone(&website_hub)),
                    visitor_verification: visitor_verification.clone(),
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| CompanyError(error.cause))?;
        let directory: Arc<dyn Connectors> =
            Arc::new(crate::connector_host::Directory::new(kinds, start.clock));
        let ephemeral = Arc::new(EphemeralTracker::new());
        *self.hosted.lock().unwrap_or_else(PoisonError::into_inner) = Some(HostedState {
            connectors: Arc::clone(&directory),
            ephemeral: Arc::clone(&ephemeral),
            gate: gate.clone(),
            website_hub,
            visitor_verification,
        });
        let alert_ports: Arc<dyn CompanyPorts> = Arc::new(AlertPorts {
            builders: self.builders.clone(),
            gate,
            meter: self.meter.clone(),
        });
        crate::connector_host::Connections::start(crate::connector_host::StartConnections {
            home: start.home,
            current: start.current,
            connectors: directory,
            ephemeral,
            publisher: start.publisher,
            alert_ports: Some(alert_ports),
            env: start.env.clone(),
            supervise: start.supervise,
            meter: self.meter.clone(),
        })
        .map(|connections| Box::new(connections) as Box<dyn CompanySupervision>)
        .map_err(company_error)
    }

    fn conversation_handler(
        &self,
        cx: ConversationConsumerContext,
    ) -> Result<Arc<dyn KeyedHandler>, CompanyError> {
        let (connectors, ephemeral, gate) = self
            .hosted()
            .ok_or_else(|| CompanyError("company connector host has not started yet".into()))?;
        let alert_ports: Arc<dyn CompanyPorts> = Arc::new(AlertPorts {
            builders: self.builders.clone(),
            gate: gate.clone(),
            meter: self.meter.clone(),
        });
        let transcriber = Arc::new(OpenAiTranscriber::new(gate, self.meter.clone()));
        let visitor_deps = super::_visitor::VisitorRuntimeDeps {
            meter: self.meter.clone(),
            extra_smtp_root_ca_der: self.extra_smtp_root_ca_der.clone(),
            ..Default::default()
        };
        Ok(Arc::new(
            ConversationHandler::new(HandlerArgs {
                home: cx.home,
                current: cx.current,
                connectors,
                ephemeral,
                transcriber,
                alert_ports: Some(alert_ports),
                env: cx.env,
                runtimes: Arc::new(cx.runtimes),
                clock: cx.clock,
                session_attribution: cx.session_attribution,
            })
            .with_visitor_deps(visitor_deps),
        ))
    }

    fn status(&self, home: &Home, now: Timestamp) -> Result<serde_json::Value, CompanyError> {
        let status = status_at(home, now).map_err(company_error)?;
        serde_json::to_value(status).map_err(company_error)
    }

    fn send_operator_alert(
        &self,
        home: &Home,
        env: &Env,
        target: &ConnectorNotify,
        text: &str,
        now: Timestamp,
    ) -> Result<(), CompanyError> {
        send_operator_alert_with(
            super::_outbound::ConnectorKinds {
                builders: &self.builders,
                meter: &self.meter,
            },
            self.hosted().map(|(_, _, gate)| gate),
            home,
            env,
            target,
            text,
            now,
        )
    }

    fn deliver_website_chat_reply(
        &self,
        home: &Home,
        company: &instrukt_core::ids::ProjectSlug,
        connector: &str,
        conversation: &str,
        seq: i64,
        now: Timestamp,
    ) -> Result<(), CompanyError> {
        let (hub, verification) = {
            let guard = self.hosted.lock().unwrap_or_else(PoisonError::into_inner);
            match guard.as_ref() {
                Some(state) => (
                    Arc::clone(&state.website_hub),
                    state.visitor_verification.clone(),
                ),
                None => {
                    return Err(CompanyError(
                        "website chat connector host is not active in this process".into(),
                    ));
                }
            }
        };
        instrukt_outside::runtime::block_on(crate::website_chat::deliver_persisted_reply(
            crate::website_chat::ReplyDeliveryContext {
                home,
                hub: &hub,
                verification: verification.as_deref(),
                meter: &self.meter,
                company,
                connector,
                conversation,
                seq,
                now,
                extra_root_ca_der: self.extra_smtp_root_ca_der.as_deref().map(Vec::as_slice),
            },
        ))
        .map_err(company_error)?
        .map(|_| ())
    }

    fn conversation_intake(
        &self,
        env: &Env,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> Option<Arc<dyn ConversationIntake>> {
        Some(conversation_intake(
            self.builders.clone(),
            env.clone(),
            self.meter.clone(),
            clock,
        ))
    }
}

impl CompanySupervision for crate::connector_host::Connections {
    fn check(&mut self) {
        crate::connector_host::Connections::check(self);
    }
}
