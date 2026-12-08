//! Company ports exposed to the runner.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use instrukt_core::config::Admitted;
use instrukt_core::home::Home;
use instrukt_runner::consumers::KeyedHandler;
use instrukt_runner::interfaces::{
    CompanyError, CompanyStart, CompanySupervision, ConversationConsumerContext,
};
use jiff::Timestamp;

use crate::connector_host::Connectors;

use super::_ephemeral::EphemeralTracker;
use super::_handler::{ConversationHandler, HandlerArgs};
use super::_intake::admitted_demand;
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
    builders: Vec<crate::BuildKind>,
    meter: instrukt_outside::CallMeter,
    hosted: Mutex<Option<HostedState>>,
}

impl Ports {
    pub fn new(builders: Vec<crate::BuildKind>, meter: instrukt_outside::CallMeter) -> Self {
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
            .map(|build| {
                let lookup = |name: &str| start.env.get(name).map(str::to_owned);
                build(&lookup, gate.clone(), self.meter.clone(), "connector.slack")
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| CompanyError(error.cause))?;
        let directory: Arc<dyn Connectors> =
            Arc::new(crate::connector_host::Directory::new(kinds, start.clock));
        let ephemeral = Arc::new(EphemeralTracker::new());
        *self.hosted.lock().unwrap_or_else(PoisonError::into_inner) = Some(HostedState {
            connectors: Arc::clone(&directory),
            ephemeral: Arc::clone(&ephemeral),
            gate,
        });
        crate::connector_host::Connections::start(crate::connector_host::StartConnections {
            home: start.home,
            current: start.current,
            connectors: directory,
            ephemeral,
            publisher: start.publisher,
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
        let transcriber = Arc::new(OpenAiTranscriber::new(gate, self.meter.clone()));
        Ok(Arc::new(ConversationHandler::new(HandlerArgs {
            home: cx.home,
            current: cx.current,
            connectors,
            ephemeral,
            transcriber,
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
}

impl CompanySupervision for crate::connector_host::Connections {
    fn check(&mut self) {
        crate::connector_host::Connections::check(self);
    }
}
