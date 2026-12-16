//! Company ports exposed to the runner.
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use instrukt_connector::{
    IngressOutcome, IngressRoute, IngressVerifyError, Kind, RequestContext, TargetKind, TargetSpec,
};
use instrukt_core::config::{Admitted, ConnectorNotify, ConversationRoute, Env};
use instrukt_core::home::Home;
use instrukt_runner::consumers::KeyedHandler;
use instrukt_runner::interfaces::{
    AcceptedConversationSubmission, CompanyError, CompanyPorts, CompanyStart, CompanySupervision,
    ConversationConsumerContext, ConversationIngressRequest, ConversationIntake,
    ConversationIntakeError, ConversationVerifyOutcome,
};
use jiff::Timestamp;

use crate::connector_host::Connectors;

use super::_binding::{current_push_registration, validate_incoming_context};
use super::_ephemeral::EphemeralTracker;
use super::_handler::{ConversationHandler, HandlerArgs};
use super::_intake::{InboundConversationMessage, admitted_demand, message_id};
use super::_status::status_at;
use super::_store::{prune_removed_connectors, prune_settled_turns};
use super::_transcribe::OpenAiTranscriber;
use super::read_back;

struct HostedState {
    connectors: Arc<dyn Connectors>,
    ephemeral: Arc<EphemeralTracker>,
    gate: instrukt_outside::Gate,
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
            clock,
            Arc::new(std::time::Instant::now),
            instrukt_outside::Report::log(),
        );
        Self {
            builders,
            env,
            meter,
            gate,
            kinds: Mutex::new(BTreeMap::new()),
        }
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
            .ok_or(ConversationIntakeError::Conflict)?;
        let lookup = |name: &str| self.env.get(name).map(str::to_owned);
        let caller = format!("ingress.{}", entry.declaration.key);
        let built: Arc<dyn Kind> = Arc::from(
            (entry.build)(&lookup, self.gate.clone(), self.meter.clone(), &caller)
                .map_err(|err| ConversationIntakeError::Unavailable(err.cause))?,
        );
        let mut guard = self.kinds.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Arc::clone(
            guard.entry(key.to_owned()).or_insert_with(|| built),
        ))
    }
}

impl ConversationIntake for CompanyConversationIntake {
    fn verify_http<'a>(
        &'a self,
        request: ConversationIngressRequest<'a>,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<ConversationVerifyOutcome, ConversationIntakeError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let kind = self.kind_for(&request.route.kind)?;
            let canonical = request.route.canonical_registration();
            let ingress_route = IngressRoute {
                kind: &request.route.kind,
                connector: request.route.connector.as_str(),
                registration: &request.route.registration,
                canonical_registration: &canonical,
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
                kind.verify_ingress(ingress_route, request.authorization, request.body),
            )
            .await
            .map_err(|_| {
                ConversationIntakeError::Unavailable("provider verification timed out".into())
            })?;

            match verified {
                Ok(IngressOutcome::Ignored) => Ok(ConversationVerifyOutcome::Ignored),
                Ok(IngressOutcome::Addressed(incoming)) => {
                    let msg_id = message_id(request.route.company.as_str(), &incoming);
                    let wire = InboundConversationMessage {
                        company: request.route.company.to_string(),
                        incoming: *incoming,
                    };
                    let payload = serde_json::to_vec(&wire)
                        .map_err(|_| ConversationIntakeError::Malformed)?;
                    Ok(ConversationVerifyOutcome::Addressed(
                        AcceptedConversationSubmission { msg_id, payload },
                    ))
                }
                Err(IngressVerifyError::Unauthorized(_)) => {
                    Err(ConversationIntakeError::Unauthorized)
                }
                Err(IngressVerifyError::Malformed(_)) => Err(ConversationIntakeError::Malformed),
                Err(IngressVerifyError::Unavailable(err)) => {
                    Err(ConversationIntakeError::Unavailable(err.cause))
                }
            }
        })
    }

    fn validate_local_acceptance(
        &self,
        home: &Home,
        admitted: Option<&Admitted>,
        route: &ConversationRoute,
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

        let admitted_route = current
            .conversation_route(&route.route)
            .ok_or(ConversationIntakeError::Conflict)?;
        let expected_reg = route.canonical_registration();
        if admitted_route.kind != route.kind
            || admitted_route.company != route.company
            || admitted_route.connector != route.connector
            || admitted_route.computer != route.computer
            || admitted_route.canonical_registration() != expected_reg
        {
            return Err(ConversationIntakeError::Conflict);
        }

        let live_reg = current_push_registration(current, &route.company, route.connector.as_str())
            .map_err(|_| ConversationIntakeError::Conflict)?;
        if live_reg.as_deref() != Some(expected_reg.as_str()) {
            return Err(ConversationIntakeError::Conflict);
        }

        let wire: InboundConversationMessage =
            serde_json::from_slice(payload).map_err(|_| ConversationIntakeError::Malformed)?;
        if wire.company != route.company.as_str()
            || wire.incoming.connector != route.connector.as_str()
        {
            return Err(ConversationIntakeError::Conflict);
        }
        validate_incoming_context(&wire.incoming, Some(&expected_reg))
            .map_err(|_| ConversationIntakeError::Conflict)?;
        let expected_msg_id = message_id(route.company.as_str(), &wire.incoming);
        if msg_id != expected_msg_id {
            return Err(ConversationIntakeError::Malformed);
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
        }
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

    fn pending_legacy_proposal_stores(
        &self,
        home: &Home,
    ) -> Result<Vec<instrukt_runner::interfaces::LegacyProposalStore>, CompanyError> {
        crate::proposals::pending_legacy_stores(home)
    }

    fn migrate_legacy_proposal_store(
        &self,
        home: &Home,
        company: &instrukt_core::ids::ProjectSlug,
    ) -> Result<usize, CompanyError> {
        crate::proposals::migrate_legacy_store(home, company)
    }

    fn maintain_conversations(
        &self,
        home: &Home,
        _admitted: &Admitted,
        now: Timestamp,
    ) -> Result<(), CompanyError> {
        prune_settled_turns(home, now).map_err(company_error)?;
        prune_removed_connectors(home).map_err(company_error)?;
        Ok(())
    }

    fn legacy_read_back_watermarks(
        &self,
        home: &Home,
    ) -> Result<BTreeMap<(String, String), i64>, CompanyError> {
        read_back::legacy_retained_until(home).map_err(company_error)
    }

    fn packet_ref(&self, content: &str, boundary: &str) -> Option<String> {
        super::_cold_history::packet_for(content, boundary)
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
        let kinds = self
            .builders
            .iter()
            .map(|entry| {
                let lookup = |name: &str| start.env.get(name).map(str::to_owned);
                let caller = format!("connector.{}", entry.declaration.key);
                (entry.build)(&lookup, gate.clone(), self.meter.clone(), &caller)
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
        Ok(Arc::new(ConversationHandler::new(HandlerArgs {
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
        })))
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
