//! Shared test doubles for runner unit tests.

use std::path::Path;
use std::sync::{Arc, Mutex};

use instrukt_core::config::{Admitted, ConnectorNotify, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::CommitSha;
use jiff::Timestamp;

use crate::interfaces::{
    ColdMembership, CompanyError, CompanyPorts, CompanyStart, CompanySupervision,
    ConversationConsumerContext, HistoryScope, ProposalSource, ProposalStoreCondition,
    UnestablishedProposal,
};

type MembershipFn =
    Box<dyn Fn(&Home) -> Result<Arc<dyn ColdMembership>, CompanyError> + Send + Sync>;

/// Configurable [`CompanyPorts`] test double shared across runner unit tests.
#[derive(Default)]
pub(crate) struct FakeCompanyPorts {
    history_scope: Option<Result<HistoryScope, String>>,
    cold_membership: Option<MembershipFn>,
    fail_alert: Option<String>,
    sent_alerts: Mutex<Vec<(ConnectorNotify, String)>>,
    owned_sessions: Vec<instrukt_core::ids::SessionRef>,
    fail_owns_session: Option<String>,
}

impl FakeCompanyPorts {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn with_history_scope(mut self, scope: Result<HistoryScope, String>) -> Self {
        self.history_scope = Some(scope);
        self
    }

    pub(crate) fn with_cold_membership(
        mut self,
        f: impl Fn(&Home) -> Result<Arc<dyn ColdMembership>, CompanyError> + Send + Sync + 'static,
    ) -> Self {
        self.cold_membership = Some(Box::new(f));
        self
    }

    pub(crate) fn with_failing_alert(mut self, message: impl Into<String>) -> Self {
        self.fail_alert = Some(message.into());
        self
    }

    pub(crate) fn sent_alerts(&self) -> Vec<(ConnectorNotify, String)> {
        self.sent_alerts.lock().unwrap().clone()
    }

    pub(crate) fn with_owned_session(mut self, session: instrukt_core::ids::SessionRef) -> Self {
        self.owned_sessions.push(session);
        self
    }

    pub(crate) fn with_failing_owns_session(mut self, message: impl Into<String>) -> Self {
        self.fail_owns_session = Some(message.into());
        self
    }
}

impl CompanyPorts for FakeCompanyPorts {
    fn history_scope(&self, _home: &Home) -> Result<HistoryScope, CompanyError> {
        match &self.history_scope {
            Some(Ok(scope)) => Ok(scope.clone()),
            Some(Err(err)) => Err(CompanyError(err.clone())),
            None => Err(CompanyError("company history scope is unavailable".into())),
        }
    }

    fn cold_membership(&self, home: &Home) -> Result<Arc<dyn ColdMembership>, CompanyError> {
        match &self.cold_membership {
            Some(f) => f(home),
            None => Err(CompanyError(
                "company history membership is unavailable".into(),
            )),
        }
    }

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

    fn status(
        &self,
        _: &Home,
        _: Timestamp,
        _: Option<&instrukt_core::config::Admitted>,
    ) -> Result<serde_json::Value, CompanyError> {
        Ok(serde_json::json!({}))
    }

    fn role_sessions(&self, _: &Home) -> Result<Vec<crate::interfaces::RoleSession>, CompanyError> {
        Ok(Vec::new())
    }

    fn owns_session(
        &self,
        _: &Home,
        session: &instrukt_core::ids::SessionRef,
    ) -> Result<bool, CompanyError> {
        if let Some(error) = &self.fail_owns_session {
            return Err(CompanyError(error.clone()));
        }
        Ok(self.owned_sessions.iter().any(|owned| owned == session))
    }

    fn admitted_proposal(
        &self,
        _: &Home,
        _: &Path,
        _: &CommitSha,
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

    fn proposal_store(&self, _: &Home, _: &Path) -> Result<ProposalStoreCondition, CompanyError> {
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
        if let Some(err) = &self.fail_alert {
            return Err(CompanyError(err.clone()));
        }
        self.sent_alerts
            .lock()
            .unwrap()
            .push((target.clone(), text.to_owned()));
        Ok(())
    }
}
