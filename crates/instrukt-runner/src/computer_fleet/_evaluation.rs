//! Hosting the evaluation kind's answering
//! (`project/instrukt/spec/domain/runner`, "Fleet query and membership"):
//! wherever a cluster endpoint is configured, whether or not history is
//! on, `instrukt run` answers on a responder of its own and `instrukt tick`
//! in a step before its wake, and each keeps this computer's membership
//! entry. The answer is work's, obtained through
//! [`EvaluationAnswers`] and returned as work gave it; answering writes no
//! report.

use std::sync::Arc;
use std::time::{Duration, Instant};

use instrukt_core::config::{Configuration, Current, Env, NATS_KEY, ReleaseChannel};
use instrukt_core::home::Home;
use instrukt_core::machine::{self, MachineId};
use jiff::Timestamp;
use serde_json::{Map, Value};

use super::_compatibility::Advertisement;
use super::_failure::{Clock, FailureFile, FailureRecorder, WORKER};
use super::_members;
use super::_query::{EVALUATION, Unopened, open, take, waiting};
use super::_responder::{Answering, PollError, Responder, ResponderSpec, answer_request};
use crate::interfaces::{EvaluationAnswers, HistoryScope, RunnerWiring};
use crate::transport::{NatsClient, NatsError};

/// Whether this home may participate in the operator evaluation fleet.
/// Company environments never join, advertise, or answer evaluation queries;
/// unreadable scope fails closed with a warning.
fn fleet_evaluation_allowed(home: &Home, wiring: &RunnerWiring) -> bool {
    match wiring.company.as_ref().map(|c| c.history_scope(home)) {
        None | Some(Ok(HistoryScope::Operator)) => true,
        Some(Ok(HistoryScope::Company(_))) => false,
        Some(Err(error)) => {
            tracing::warn!(
                event = "eval_fleet_scope_unreadable",
                worker = WORKER,
                error = %error.0
            );
            false
        }
    }
}

/// How often a running responder writes its membership entry again.
const MEMBERSHIP_INTERVAL: Duration = Duration::from_secs(30);

/// The evaluation kind's answering on this computer.
pub(super) struct Evaluating {
    answers: Arc<dyn EvaluationAnswers>,
    /// The membership entry a responder keeps from its poll loop; a tick
    /// writes its entry itself.
    membership: Option<Membership>,
}

/// A responder's membership entry: this computer, the clock its last-seen
/// time is read from, what it advertises, and when it was last written.
struct Membership {
    computer: MachineId,
    clock: Clock,
    advertisement: Advertisement,
    kept: Option<Instant>,
}

impl Answering for Evaluating {
    fn answer(&self, payload: Map<String, Value>) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.answers.answer(Value::Object(payload))?)
    }

    fn answered(&self, elapsed: Duration) {
        tracing::debug!(
            event = "eval_request_answered",
            duration_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        );
    }

    fn tend(&mut self, cluster: &NatsClient) -> Result<(), NatsError> {
        if let Some(membership) = &mut self.membership
            && membership
                .kept
                .is_none_or(|kept| kept.elapsed() >= MEMBERSHIP_INTERVAL)
        {
            _members::write(
                cluster,
                &membership.computer,
                (membership.clock)(),
                &membership.advertisement,
            )?;
            membership.kept = Some(Instant::now());
        }
        Ok(())
    }
}

/// `instrukt tick`'s fleet step, before the rest of its wake: where a
/// cluster endpoint is configured and work's answering is wired, it sets
/// this computer's membership entry and answers every unexpired evaluation
/// request waiting for it when the step starts; later arrivals wait for the
/// next tick. A failure is recorded in the computer fleet's failure file and
/// ends the step, and the tick goes on; a successful step removes the file,
/// as does having no cluster endpoint configured.
pub(crate) fn tick_step(
    home: &Home,
    config: &Configuration,
    wiring: &RunnerWiring,
    now: Timestamp,
) {
    if !fleet_evaluation_allowed(home, wiring) {
        return;
    }
    let Some(answers) = &wiring.evaluation else {
        return;
    };
    let mut failure = FailureFile::new(home, Arc::new(move || now));
    let fleet = match open(config) {
        Ok(fleet) => fleet,
        Err(Unopened::NotConfigured) => {
            failure.record(None);
            return;
        }
        Err(Unopened::Unusable(error)) => {
            tracing::warn!(event = "computer_fleet_unusable", worker = WORKER, %error);
            failure.record(Some(&error.to_string()));
            return;
        }
    };
    let computer = match machine::machine_id(home) {
        Ok(computer) => computer,
        Err(error) => {
            tracing::error!(event = "fleet_step_failed", worker = WORKER, %error);
            failure.record(Some(&error.to_string()));
            return;
        }
    };
    let channel = match config.release_channel() {
        Ok(channel) => channel,
        Err(error) => {
            tracing::warn!(event = "fleet_step_failed", worker = WORKER, %error);
            failure.record(Some(&error.to_string()));
            return;
        }
    };
    let advertisement = Advertisement::for_channel(channel);
    let evaluating = Evaluating {
        answers: Arc::clone(answers),
        membership: None,
    };
    let step = || -> Result<(), NatsError> {
        let cluster = fleet.cluster()?;
        _members::write(&cluster, &computer, now, &advertisement)?;
        let waiting =
            usize::try_from(waiting(&cluster, EVALUATION, &computer)?).unwrap_or(usize::MAX);
        if waiting == 0 {
            return Ok(());
        }
        for request in take(&cluster, EVALUATION, &computer, waiting, None)? {
            match answer_request(EVALUATION, &cluster, &evaluating, &request) {
                Ok(()) | Err(PollError::Off) => {}
                Err(PollError::Transport(error)) => return Err(error),
                Err(PollError::Invalid(reason)) => {
                    tracing::error!(event = "fleet_request_unanswered", worker = WORKER, %reason);
                }
            }
        }
        Ok(())
    };
    match step() {
        Ok(()) => {
            failure.record(None);
        }
        Err(error) => {
            tracing::warn!(event = "fleet_step_failed", worker = WORKER, %error);
            failure.record(Some(&error.to_string()));
        }
    }
}

/// `instrukt run`'s evaluation responder, started and restarted on its
/// wakes.
#[derive(Default)]
pub(crate) struct EvaluationHost {
    responder: Option<Responder>,
    /// The cluster endpoint settings the responder was started on.
    settings: Option<serde_yaml_ng::Value>,
    /// The release channel the responder was started on.
    channel: Option<ReleaseChannel>,
}

impl EvaluationHost {
    /// Starts the responder where a cluster endpoint is configured and
    /// work's answering is wired, independently of `modules.history`; starts
    /// it again when the cluster settings or release channel change or its
    /// thread ended. A configured endpoint that cannot be used is recorded in
    /// the failure file and retried on the next wake; with none configured the
    /// file is removed.
    pub(crate) fn refresh(
        &mut self,
        home: &Home,
        env: &Env,
        current: &Current,
        wiring: &RunnerWiring,
        clock: &Clock,
    ) {
        if !fleet_evaluation_allowed(home, wiring) {
            self.responder = None;
            return;
        }
        let Some(answers) = &wiring.evaluation else {
            self.responder = None;
            return;
        };
        let admitted = current.get();
        let settings = admitted.global().get(Some(NATS_KEY), env).ok();
        let channel = admitted.global().release_channel().ok();
        if self.responder.is_some() && self.settings != settings {
            tracing::info!(
                event = "fleet_responder_restarted",
                worker = WORKER,
                cause = "transport settings changed"
            );
            self.responder = None;
        } else if self.responder.is_some() && self.channel != channel {
            tracing::info!(
                event = "fleet_responder_restarted",
                worker = WORKER,
                cause = "release channel changed"
            );
            self.responder = None;
        }
        if self.responder.as_ref().is_some_and(Responder::ended) {
            tracing::warn!(event = "fleet_responder_restarted", worker = WORKER);
            self.responder = None;
        }
        if self.responder.is_some() {
            return;
        }
        // The host's own record, apart from the responder's: what it knows
        // it recorded starts unknown on each wake.
        let mut failure = FailureFile::new(home, Arc::clone(clock));
        let fleet = match open(admitted.global()) {
            Ok(fleet) => fleet,
            Err(Unopened::NotConfigured) => {
                failure.record(None);
                return;
            }
            Err(Unopened::Unusable(error)) => {
                tracing::warn!(event = "computer_fleet_unusable", worker = WORKER, %error);
                failure.record(Some(&error.to_string()));
                return;
            }
        };
        let resolved_channel = match admitted.global().release_channel() {
            Ok(channel) => channel,
            Err(error) => {
                tracing::error!(event = "fleet_responder_unstarted", worker = WORKER, %error);
                failure.record(Some(&error.to_string()));
                return;
            }
        };
        let started = machine::machine_id(home)
            .map_err(super::StartError::from)
            .and_then(|computer| {
                Responder::start(
                    home,
                    ResponderSpec {
                        kind: EVALUATION,
                        worker: WORKER,
                    },
                    &fleet,
                    Evaluating {
                        answers: Arc::clone(answers),
                        membership: Some(Membership {
                            computer,
                            clock: Arc::clone(clock),
                            advertisement: Advertisement::for_channel(resolved_channel),
                            kept: None,
                        }),
                    },
                    FailureFile::new(home, Arc::clone(clock)),
                )
            });
        match started {
            Ok(responder) => {
                self.responder = Some(responder);
                self.settings = settings;
                self.channel = Some(resolved_channel);
            }
            Err(error) => {
                tracing::error!(event = "fleet_responder_unstarted", worker = WORKER, %error);
                failure.record(Some(&error.to_string()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use instrukt_core::config::{Admitted, Configuration, Current, Env, GLOBAL_SCHEMA_VERSION};
    use instrukt_core::home::Home;
    use instrukt_core::ids::ProjectSlug;

    use super::{EvaluationHost, fleet_evaluation_allowed, tick_step};
    use crate::interfaces::{
        CompanyError, CompanyPorts, CompanyStart, CompanySupervision, ConversationConsumerContext,
        EvaluationAnswers, HistoryScope, ProposalSource, ProposalStoreCondition, RunnerWiring,
        UnestablishedProposal,
    };

    struct StubCompany {
        scope: Result<HistoryScope, String>,
    }

    impl CompanyPorts for StubCompany {
        fn history_scope(&self, _home: &Home) -> Result<HistoryScope, CompanyError> {
            self.scope.clone().map_err(CompanyError)
        }
        fn demand(&self, _admitted: &Admitted) -> bool {
            false
        }
        fn start(
            &self,
            _start: CompanyStart<'_>,
        ) -> Result<Box<dyn CompanySupervision>, CompanyError> {
            Err(CompanyError("unused".into()))
        }
        fn conversation_handler(
            &self,
            _ctx: ConversationConsumerContext,
        ) -> Result<std::sync::Arc<dyn crate::consumers::KeyedHandler>, CompanyError> {
            Err(CompanyError("unused".into()))
        }
        fn status(
            &self,
            _home: &Home,
            _now: jiff::Timestamp,
        ) -> Result<serde_json::Value, CompanyError> {
            Ok(serde_json::json!({}))
        }
        fn admitted_proposal(
            &self,
            _home: &Home,
            _root: &std::path::Path,
            _head: &instrukt_core::ids::CommitSha,
            _source: ProposalSource,
        ) -> Result<bool, CompanyError> {
            Ok(false)
        }
        fn unestablished_proposals(
            &self,
            _home: &Home,
            _root: &std::path::Path,
        ) -> Result<Vec<UnestablishedProposal>, CompanyError> {
            Ok(Vec::new())
        }
        fn proposal_store(
            &self,
            _home: &Home,
            _root: &std::path::Path,
        ) -> Result<ProposalStoreCondition, CompanyError> {
            Err(CompanyError("unused".into()))
        }
    }

    struct StubAnswers;
    impl EvaluationAnswers for StubAnswers {
        fn answer(
            &self,
            _request: serde_json::Value,
        ) -> Result<serde_json::Value, serde_json::Error> {
            Ok(serde_json::json!({}))
        }
    }

    #[test]
    fn company_scope_and_unreadable_scope_gate_fleet_evaluation() {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        instrukt_core::fsx::create_dir_all(home.root()).unwrap();
        // Configure an unusable NATS endpoint: if the gate failed open, tick_step/refresh
        // would write a fleet failure file.
        instrukt_core::fsx::write(
            home.root().join("instrukt.yaml"),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nnats:\n  local: {{url: 'nats://127.0.0.1:1'}}\n  cluster: {{url: 'nats://127.0.0.1:1'}}\n"
            ),
        )
        .unwrap();
        let config = Configuration::load_global(&home).unwrap();
        let admitted = Admitted::load(&home).unwrap();
        let current = Current::new(admitted.generation);
        let env = Env::default();
        let now: jiff::Timestamp = "2026-12-08T10:00:00Z".parse().unwrap();
        let clock: super::Clock = Arc::new(move || now);

        for scope in [
            Ok(HistoryScope::Company(ProjectSlug::parse("acme").unwrap())),
            Err("unreadable company home".into()),
        ] {
            let wiring = RunnerWiring {
                company: Some(Arc::new(StubCompany { scope })),
                evaluation: Some(Arc::new(StubAnswers)),
                ..RunnerWiring::default()
            };
            assert!(!fleet_evaluation_allowed(&home, &wiring));
            tick_step(&home, &config, &wiring, now);
            let mut host = EvaluationHost::default();
            host.refresh(&home, &env, &current, &wiring, &clock);
            assert!(host.responder.is_none());
            assert!(
                !home.root().join("state/runner-workers").exists(),
                "gated company/unreadable scope must not attempt fleet open or write worker state"
            );
        }

        // Operator scope is permitted.
        let operator_wiring = RunnerWiring {
            company: Some(Arc::new(StubCompany {
                scope: Ok(HistoryScope::Operator),
            })),
            evaluation: Some(Arc::new(StubAnswers)),
            ..RunnerWiring::default()
        };
        assert!(fleet_evaluation_allowed(&home, &operator_wiring));
    }
}
