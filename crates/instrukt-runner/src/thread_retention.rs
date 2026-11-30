//! Capture- and extraction-guarded native retention with durable effect identities.
mod _eligibility;
mod _store;

use crate::{
    history::{Capture, SelectionRevision},
    interfaces::{BehavioralExtractionPort, ColdMembership, ProjectRef, RunnerWiring},
    runtime::{
        RuntimeAdapter,
        purge::{
            Cleanup, InventoryThread, LossSet, PurgeCommand, PurgeCommandId, PurgeInventory,
            PurgeObservation, PurgeOutcome, PurgeUnsupported,
        },
    },
    state::RunnerState,
};
pub use _eligibility::Deferral;
use _eligibility::{DialogueEvidence, Evidence, Release};
use _store::{Intent, Journal, Phase};
use instrukt_core::{
    config::{Admitted, Env},
    home::Home,
    ids::{ProjectSlug, SessionRef},
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

const ATTEMPTS: usize = 20;
const OUTSTANDING: usize = 64;
const OBSERVATIONS: usize = 64;
const REPORT_ENTRIES: usize = 128;
const PASS_BUDGET: Duration = Duration::from_secs(120);

#[derive(Debug, thiserror::Error)]
pub enum RetentionError {
    #[error(transparent)]
    Admission(#[from] instrukt_core::config::AdmissionError),
    #[error(transparent)]
    Store(#[from] instrukt_core::state_db::StoreError),
    #[error(transparent)]
    State(#[from] instrukt_core::state_db::StateDbError),
    #[error(transparent)]
    Sql(#[from] instrukt_core::state_db::rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("retention state exceeds its resource bound")]
    Budget,
    #[error("retention state needs a compatible owner build")]
    StorageShape,
}

impl RetentionError {
    /// Another pass holds the journal's writer lock and is doing this work.
    fn contended(&self) -> bool {
        matches!(
            self,
            Self::Store(instrukt_core::state_db::StoreError::Lock(
                instrukt_core::fsx::FsError::LockTimeout { .. }
            ))
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outcome {
    Off,
    Unsupported { reason: PurgeUnsupported },
    Deferred { cause: Deferral },
    Changed,
    ExternallyAbsent,
    Unsubmitted,
    Accepted,
    Uncertain,
    Rejected,
    Deleted { cleanup: Cleanup },
    Failed,
}
impl Outcome {
    fn terminal(&self) -> bool {
        matches!(
            self,
            Self::Changed
                | Self::ExternallyAbsent
                | Self::Rejected
                | Self::Deleted {
                    cleanup: Cleanup::Completed
                }
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub outcome: Outcome,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub at: Timestamp,
    pub outcomes: Vec<Entry>,
}
impl Report {
    fn push(&mut self, session: Option<SessionRef>, command: Option<String>, outcome: Outcome) {
        if self.outcomes.len() < REPORT_ENTRIES {
            self.outcomes.push(Entry {
                session,
                command,
                outcome,
            });
        }
    }
}

/// Only recurring diagnostic causes are held in memory; effects live in the journal.
#[derive(Debug, Default)]
pub struct Reported {
    last: BTreeMap<String, String>,
}
impl Reported {
    /// A pass in its own process continues from the last published report, so
    /// an outcome unchanged since then is not announced again.
    pub fn resume(home: &Home) -> Self {
        match _store::read(home) {
            Ok(retained) => Self {
                last: retained.last_pass.as_ref().map(causes).unwrap_or_default(),
            },
            Err(error) => {
                tracing::debug!(event="thread_retention_last_pass_unread",%error);
                Self::default()
            }
        }
    }
    fn publish(&mut self, report: &Report) {
        for entry in &report.outcomes {
            if self.last.get(&subject(entry)) != Some(&format!("{:?}", entry.outcome)) {
                tracing::info!(event="thread_retention_outcome",session=?entry.session,command=?entry.command,outcome=?entry.outcome);
            }
        }
        self.last = causes(report);
    }
}
fn subject(entry: &Entry) -> String {
    entry
        .session
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| "pass".into())
}
fn causes(report: &Report) -> BTreeMap<String, String> {
    report
        .outcomes
        .iter()
        .map(|entry| (subject(entry), format!("{:?}", entry.outcome)))
        .collect()
}

#[derive(Serialize)]
pub struct Status {
    pub enabled: Option<bool>,
    #[serde(flatten)]
    pub retained: _store::Retained,
}
pub fn status(home: &Home) -> Result<Status, RetentionError> {
    let enabled = match Admitted::load(&home.for_inspection()) {
        Ok(candidate) => Some(candidate.generation.thread_retention().is_some()),
        Err(error) => {
            tracing::warn!(event="thread_retention_admission_unavailable",%error);
            None
        }
    };
    Ok(Status {
        enabled,
        retained: _store::read(home)?,
    })
}

pub struct Pass {
    home: Home,
    env: Env,
    wiring: RunnerWiring,
}
impl Pass {
    pub fn prepare(
        home: &Home,
        env: &Env,
        admitted: &Admitted,
        wiring: &RunnerWiring,
    ) -> Option<Self> {
        admitted.thread_retention()?;
        Some(Self {
            home: home.clone(),
            env: env.clone(),
            wiring: wiring.clone(),
        })
    }
    pub fn run(self, now: Timestamp, reported: &mut Reported) {
        let result = self.execute(now);
        match result {
            Ok(report) => {
                reported.publish(&report);
                crate::state::worker_state(&self.home, "thread-retention", None);
            }
            Err(error) if error.contended() => {
                tracing::debug!(event="thread_retention_contended",%error);
            }
            Err(error) => {
                tracing::warn!(event="thread_retention_failed",%error);
                crate::state::worker_state(
                    &self.home,
                    "thread-retention",
                    Some(&error.to_string()),
                );
            }
        }
    }
    fn execute(&self, now: Timestamp) -> Result<Report, RetentionError> {
        let deadline = Instant::now() + PASS_BUDGET;
        let mut journal = Journal::open(&self.home)?;
        journal.retire_delivered()?;
        let mut intents = journal.outstanding()?;
        let mut report = Report {
            at: now,
            outcomes: Vec::new(),
        };
        let mut attempts = 0;
        // Recorded/ambiguous commands reconcile before any new identity is admitted.
        for intent in &mut intents {
            if intent.phase.terminal() {
                report.push(
                    Some(intent.command.observed.root.clone()),
                    Some(intent.command.id.as_str().into()),
                    outcome_of_phase(intent.phase),
                );
                continue;
            }
            if attempts >= ATTEMPTS || Instant::now() >= deadline {
                break;
            }
            if intent.phase == Phase::Unsubmitted {
                continue;
            }
            attempts += 1;
            let outcome = match self
                .adapter(intent.command.observed.root.runtime.as_str())
                .and_then(|adapter| {
                    adapter
                        .purge_capability()
                        .and_then(|purge| purge.reconcile(&intent.command))
                }) {
                Ok(outcome) => settle(&mut journal, intent, outcome, true)?,
                Err(error) => {
                    tracing::warn!(event="thread_retention_reconcile_failed",command=%intent.command.id.as_str(),%error);
                    Outcome::Uncertain
                }
            };
            report.push(
                Some(intent.command.observed.root.clone()),
                Some(intent.command.id.as_str().into()),
                outcome,
            );
        }
        let outstanding = intents
            .iter()
            .filter(|intent| !intent.phase.terminal())
            .count();
        if matches!(
            self.wiring.behavioral_extraction,
            BehavioralExtractionPort::Unavailable
        ) {
            report.push(
                None,
                None,
                Outcome::Deferred {
                    cause: Deferral::ExtractionUnavailable,
                },
            );
            journal.publish(&report)?;
            return Ok(report);
        }
        let initial = match self.inventory(now, &mut report, deadline) {
            Ok(facts) => facts,
            Err(outcome) => {
                report.push(None, None, outcome);
                journal.publish(&report)?;
                return Ok(report);
            }
        };
        let mut candidates = initial
            .entries
            .values()
            .filter(|thread| {
                thread.present
                    && thread.finished_at.is_some_and(|at| at <= initial.cutoff)
                    && thread
                        .latest_activity
                        .is_some_and(|at| at <= initial.cutoff)
            })
            .cloned()
            .collect::<Vec<_>>();
        candidates.sort_by(|a, b| {
            a.latest_activity
                .cmp(&b.latest_activity)
                .then(a.session.cmp(&b.session))
        });
        let reservations = intents
            .iter()
            .map(|intent| {
                (
                    intent.command.id.clone(),
                    intent
                        .command
                        .observed
                        .members
                        .iter()
                        .map(|member| member.session.clone())
                        .collect::<BTreeSet<_>>(),
                )
            })
            .collect::<Vec<_>>();
        let mut admitted = outstanding;
        for intent in intents
            .iter_mut()
            .filter(|intent| intent.phase == Phase::Unsubmitted)
        {
            if attempts >= ATTEMPTS || Instant::now() >= deadline {
                break;
            }
            attempts += 1;
            let root = intent.command.observed.root.clone();
            let other_reservations = reservations
                .iter()
                .filter(|(command, _)| *command != intent.command.id)
                .flat_map(|(_, members)| members.iter().cloned())
                .collect::<BTreeSet<_>>();
            match self.observe(&root, now) {
                Ok(PurgeObservation::Observed(loss))
                    if loss.root == root
                        && loss.source == intent.command.observed.source
                        && loss.incarnation == intent.command.observed.incarnation =>
                {
                    match self.authorize(&loss, now, &mut report, deadline, &other_reservations) {
                        Ok(release) if Instant::now() < deadline => {
                            intent.command.observed = loss;
                            intent.evidence = release;
                            journal.record(intent)?;
                            let outcome = self.submit(&mut journal, intent, now)?;
                            report.push(
                                Some(root),
                                Some(intent.command.id.as_str().into()),
                                outcome,
                            );
                        }
                        Ok(_) => report.push(
                            Some(root),
                            Some(intent.command.id.as_str().into()),
                            Outcome::Deferred {
                                cause: Deferral::WorkBudget,
                            },
                        ),
                        Err(outcome) => report.push(
                            Some(root),
                            Some(intent.command.id.as_str().into()),
                            outcome,
                        ),
                    }
                }
                Ok(PurgeObservation::Unsupported(reason)) => report.push(
                    Some(root),
                    Some(intent.command.id.as_str().into()),
                    Outcome::Unsupported { reason },
                ),
                Ok(_) => {
                    journal.phase(intent, Phase::Changed)?;
                    report.push(
                        Some(root),
                        Some(intent.command.id.as_str().into()),
                        Outcome::Changed,
                    );
                }
                Err(error) => {
                    tracing::warn!(event="thread_retention_retry_deferred",%root,%error);
                    report.push(
                        Some(root),
                        Some(intent.command.id.as_str().into()),
                        Outcome::Deferred {
                            cause: Deferral::Unavailable,
                        },
                    );
                }
            }
        }
        let mut held_members = reservations
            .iter()
            .flat_map(|(_, members)| members.iter().cloned())
            .collect::<BTreeSet<_>>();
        for candidate in candidates.into_iter().take(OBSERVATIONS) {
            if attempts >= ATTEMPTS || Instant::now() >= deadline {
                break;
            }
            if held_members.contains(&candidate.session) {
                continue;
            }
            if admitted >= OUTSTANDING {
                report.push(
                    None,
                    None,
                    Outcome::Deferred {
                        cause: Deferral::OutstandingLimit,
                    },
                );
                break;
            }
            let root = candidate.session;
            let loss = match self.observe(&root, now) {
                Ok(PurgeObservation::Observed(loss)) if loss.root == root => loss,
                Ok(PurgeObservation::Unsupported(reason)) => {
                    report.push(Some(root), None, Outcome::Unsupported { reason });
                    continue;
                }
                Ok(PurgeObservation::Absent) => {
                    report.push(Some(root), None, Outcome::ExternallyAbsent);
                    continue;
                }
                Ok(_) => {
                    report.push(Some(root), None, Outcome::Changed);
                    continue;
                }
                Err(error) => {
                    tracing::warn!(event="thread_retention_observation_failed",%root,%error);
                    report.push(
                        Some(root),
                        None,
                        Outcome::Deferred {
                            cause: Deferral::Unavailable,
                        },
                    );
                    continue;
                }
            };
            let release = match self.authorize(&loss, now, &mut report, deadline, &held_members) {
                Ok(release) => release,
                Err(outcome) => {
                    report.push(Some(root), None, outcome);
                    continue;
                }
            };
            if Instant::now() >= deadline {
                report.push(
                    Some(root),
                    None,
                    Outcome::Deferred {
                        cause: Deferral::WorkBudget,
                    },
                );
                break;
            }
            let id = PurgeCommandId::parse(format!(
                "instrukt-purge-{}",
                instrukt_core::machine::random_hex(16)?
            ))
            .map_err(|_| RetentionError::StorageShape)?;
            let mut intent = Intent {
                command: PurgeCommand { id, observed: loss },
                evidence: release,
                phase: Phase::Prepared,
            };
            journal.record(&intent)?;
            held_members.extend(
                intent
                    .command
                    .observed
                    .members
                    .iter()
                    .map(|member| member.session.clone()),
            );
            attempts += 1;
            admitted += 1;
            let outcome = self.submit(&mut journal, &mut intent, now)?;
            report.push(Some(root), Some(intent.command.id.as_str().into()), outcome);
        }
        journal.publish(&report)?;
        Ok(report)
    }
    fn adapter(
        &self,
        runtime: &str,
    ) -> Result<Arc<dyn RuntimeAdapter>, crate::runtime::RuntimeError> {
        self.wiring.runtimes.adapter(runtime, &self.env)
    }
    fn observe(
        &self,
        root: &SessionRef,
        now: Timestamp,
    ) -> Result<PurgeObservation, crate::runtime::RuntimeError> {
        self.adapter(root.runtime.as_str())?
            .purge_capability()?
            .observe(root, now)
    }
    fn submit(
        &self,
        journal: &mut Journal,
        intent: &mut Intent,
        now: Timestamp,
    ) -> Result<Outcome, RetentionError> {
        // Consumes any earlier before-frame proof before this attempt can
        // send. A crash from here recovers through reconciliation, even when
        // this was a retry of a confirmed-unsubmitted command.
        journal.phase(intent, Phase::Prepared)?;
        let result = self
            .adapter(intent.command.observed.root.runtime.as_str())
            .and_then(|adapter| adapter.purge_capability()?.submit(&intent.command, now));
        match result {
            Ok(outcome) => settle(journal, intent, outcome, false),
            Err(error) => {
                tracing::warn!(event="thread_retention_submission_uncertain",command=%intent.command.id.as_str(),%error);
                journal.phase(intent, Phase::Uncertain)?;
                Ok(Outcome::Uncertain)
            }
        }
    }
    fn inventory(
        &self,
        now: Timestamp,
        report: &mut Report,
        deadline: Instant,
    ) -> Result<Facts, Outcome> {
        let candidate = Admitted::load(&self.home.for_inspection()).map_err(|error| {
            tracing::warn!(event="thread_retention_admission_unavailable",%error);
            Outcome::Deferred {
                cause: Deferral::Off,
            }
        })?;
        let admitted = &candidate.generation;
        let window = admitted.thread_retention().ok_or(Outcome::Off)?;
        let cutoff = now.checked_sub(window).map_err(|_| Outcome::Deferred {
            cause: Deferral::WorkBudget,
        })?;
        let runtime = admitted
            .global()
            .runner_runtime()
            .map_err(|_| Outcome::Deferred {
                cause: Deferral::Unavailable,
            })?;
        let adapter = self
            .adapter(runtime.name())
            .map_err(|_| Outcome::Unsupported {
                reason: PurgeUnsupported::MissingCapability,
            })?;
        let purge = adapter
            .purge_capability()
            .map_err(|_| Outcome::Unsupported {
                reason: PurgeUnsupported::MissingCapability,
            })?;
        let projects = admitted
            .projects()
            .iter()
            .map(|project| ProjectRef {
                slug: project.slug.clone(),
                root: project.checkout.clone(),
            })
            .collect::<Vec<_>>();
        let mut inventory = BTreeMap::new();
        let mut entries = BTreeMap::new();
        for project in &projects {
            if Instant::now() >= deadline {
                return Err(Outcome::Deferred {
                    cause: Deferral::WorkBudget,
                });
            }
            match purge.inventory(&project.root) {
                Ok(PurgeInventory::Threads(threads)) => {
                    for thread in threads {
                        if inventory
                            .insert(thread.session.clone(), project.slug.clone())
                            .is_some()
                        {
                            return Err(Outcome::Deferred {
                                cause: Deferral::ProjectChanged,
                            });
                        }
                        entries.insert(thread.session.clone(), thread);
                    }
                }
                Ok(PurgeInventory::Unsupported(reason)) => {
                    return Err(Outcome::Unsupported { reason });
                }
                Err(error) => {
                    tracing::warn!(event="thread_retention_inventory_unavailable",project=%project.slug,%error);
                    report.push(
                        None,
                        None,
                        Outcome::Deferred {
                            cause: Deferral::InventoryUnavailable,
                        },
                    );
                }
            }
        }
        let mut protected = crate::standing::held_sessions(
            &RunnerState::new(&self.home.for_inspection()),
            adapter.runtime_name(),
        )
        .map_err(|error| {
            tracing::warn!(event="thread_retention_standing_unavailable",%error);
            Outcome::Deferred {
                cause: Deferral::ProtectionUnavailable,
            }
        })?
        .into_iter()
        .collect::<BTreeSet<_>>();
        let work = self.wiring.work.as_ref().ok_or(Outcome::Deferred {
            cause: Deferral::ProtectionUnavailable,
        })?;
        for project in &projects {
            if Instant::now() >= deadline {
                return Err(Outcome::Deferred {
                    cause: Deferral::WorkBudget,
                });
            }
            protected.extend(work.open_sessions.open_work_sessions(project).map_err(|error|{tracing::warn!(event="thread_retention_work_unavailable",project=%project.slug,%error);Outcome::Deferred{cause:Deferral::ProtectionUnavailable}})?);
        }
        let company = self.wiring.company.as_ref().ok_or(Outcome::Deferred {
            cause: Deferral::MembershipUnavailable,
        })?;
        let membership = company.cold_membership(&self.home).map_err(|error| {
            tracing::warn!(event="thread_retention_membership_unavailable",%error);
            Outcome::Deferred {
                cause: Deferral::MembershipUnavailable,
            }
        })?;
        if membership.home() != self.home.root() {
            return Err(Outcome::Deferred {
                cause: Deferral::MembershipUnavailable,
            });
        }
        Ok(Facts {
            inventory,
            entries,
            protected,
            membership,
            cutoff,
            runtime: runtime.name().into(),
        })
    }
    fn authorize(
        &self,
        loss: &LossSet,
        now: Timestamp,
        report: &mut Report,
        deadline: Instant,
        reservations: &BTreeSet<SessionRef>,
    ) -> Result<Release, Outcome> {
        // These are fresh owner answers immediately before native preflight;
        // none of their transactions survives this call.
        if loss.members.is_empty() || loss.members.len() > _eligibility::MAX_LOSS_MEMBERS {
            return Err(Outcome::Deferred {
                cause: Deferral::WorkBudget,
            });
        }
        let mut facts = self.inventory(now, report, deadline)?;
        facts.protected.extend(reservations.iter().cloned());
        if loss.root.runtime.as_str() != facts.runtime {
            return Err(Outcome::Deferred {
                cause: Deferral::Changed,
            });
        }
        let selection = SelectionRevision::current(facts.membership.revision());
        let expected = loss
            .members
            .iter()
            .filter(|member| {
                member.provenance
                    == crate::runtime::purge::ConversationProvenance::HumanParticipation
                    || facts.membership.session(&member.session)
                        == crate::interfaces::Membership::Confirmed
            })
            .filter_map(|member| member.dialogue.clone())
            .collect::<Vec<_>>();
        let captures =
            crate::history::capture_many(&self.home, &loss.source, &expected, &selection);
        let dialogue = loss
            .members
            .iter()
            .map(|member| {
                let capture = captures
                    .get(&member.session.id)
                    .cloned()
                    .unwrap_or(Capture::Absent);
                (
                    member.session.clone(),
                    DialogueEvidence {
                        membership: facts.membership.session(&member.session),
                        capture,
                        selection: selection.clone(),
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let extraction = self
            .wiring
            .behavioral_extraction
            .completion(&_eligibility::coverage(self.home.root(), loss));
        _eligibility::eligible(&Evidence {
            home: self.home.root(),
            loss,
            inventory: &facts.inventory,
            protected: &facts.protected,
            dialogue: &dialogue,
            extraction: &extraction,
            cutoff: facts.cutoff,
        })
        .map_err(|cause| Outcome::Deferred { cause })
    }
}

struct Facts {
    inventory: BTreeMap<SessionRef, ProjectSlug>,
    entries: BTreeMap<SessionRef, InventoryThread>,
    protected: BTreeSet<SessionRef>,
    membership: Arc<dyn ColdMembership>,
    cutoff: Timestamp,
    runtime: String,
}

fn settle(
    journal: &mut Journal,
    intent: &mut Intent,
    outcome: PurgeOutcome,
    reconciling: bool,
) -> Result<Outcome, RetentionError> {
    let (phase, outcome) = transition(intent, &outcome, reconciling);
    journal.phase(intent, phase)?;
    Ok(outcome)
}
fn transition(intent: &Intent, outcome: &PurgeOutcome, reconciling: bool) -> (Phase, Outcome) {
    match outcome {
        PurgeOutcome::Unsubmitted
            if !matches!(
                intent.phase,
                Phase::Accepted | Phase::DeletedPending | Phase::DeletedFailed
            ) =>
        {
            (Phase::Unsubmitted, Outcome::Unsubmitted)
        }
        PurgeOutcome::Accepted
            if matches!(intent.phase, Phase::DeletedPending | Phase::DeletedFailed) =>
        {
            (intent.phase, outcome_of_phase(intent.phase))
        }
        PurgeOutcome::Accepted => (Phase::Accepted, Outcome::Accepted),
        PurgeOutcome::Uncertain => (uncertain_phase(intent.phase), Outcome::Uncertain),
        PurgeOutcome::Rejected
            if !matches!(
                intent.phase,
                Phase::Accepted | Phase::DeletedPending | Phase::DeletedFailed
            ) =>
        {
            (Phase::Rejected, Outcome::Rejected)
        }
        PurgeOutcome::Changed if !reconciling => (Phase::Changed, Outcome::Changed),
        PurgeOutcome::Absent if !reconciling => {
            (Phase::ExternallyAbsent, Outcome::ExternallyAbsent)
        }
        PurgeOutcome::Deleted { affected, cleanup }
            if affected.iter().cloned().collect::<BTreeSet<_>>()
                == intent
                    .command
                    .observed
                    .members
                    .iter()
                    .map(|member| member.session.clone())
                    .collect() =>
        {
            match cleanup {
                Cleanup::Completed => (Phase::Completed, Outcome::Deleted { cleanup: *cleanup }),
                Cleanup::Pending => (
                    Phase::DeletedPending,
                    Outcome::Deleted { cleanup: *cleanup },
                ),
                Cleanup::Failed => (Phase::DeletedFailed, Outcome::Deleted { cleanup: *cleanup }),
            }
        }
        PurgeOutcome::Unsupported { reason } => {
            (intent.phase, Outcome::Unsupported { reason: *reason })
        }
        _ => (uncertain_phase(intent.phase), Outcome::Uncertain),
    }
}
fn outcome_of_phase(phase: Phase) -> Outcome {
    match phase {
        Phase::Prepared | Phase::Uncertain => Outcome::Uncertain,
        Phase::Unsubmitted => Outcome::Unsubmitted,
        Phase::Accepted => Outcome::Accepted,
        Phase::DeletedPending => Outcome::Deleted {
            cleanup: Cleanup::Pending,
        },
        Phase::DeletedFailed => Outcome::Deleted {
            cleanup: Cleanup::Failed,
        },
        Phase::Completed => Outcome::Deleted {
            cleanup: Cleanup::Completed,
        },
        Phase::Rejected => Outcome::Rejected,
        Phase::Changed => Outcome::Changed,
        Phase::ExternallyAbsent => Outcome::ExternallyAbsent,
    }
}

fn uncertain_phase(phase: Phase) -> Phase {
    match phase {
        Phase::Accepted | Phase::DeletedPending | Phase::DeletedFailed => phase,
        _ => Phase::Uncertain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        interfaces::{BehavioralCompletion, ExtractionFacts},
        runtime::{
            cold_text::SourceIncarnation,
            purge::{
                ConversationProvenance, ExecutionRevision, LossKind, LossMember, ParentDependency,
                RealizationId,
            },
        },
    };
    #[test]
    fn a_pass_in_a_new_process_resumes_the_outcomes_already_published() {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        assert!(Reported::resume(&home).last.is_empty());
        let report = Report {
            at: Timestamp::UNIX_EPOCH,
            outcomes: vec![Entry {
                session: None,
                command: None,
                outcome: Outcome::Deferred {
                    cause: Deferral::ExtractionUnavailable,
                },
            }],
        };
        Journal::open(&home).unwrap().publish(&report).unwrap();
        assert_eq!(Reported::resume(&home).last, causes(&report));
    }
    fn intent(phase: Phase) -> Intent {
        let session = SessionRef::parse("t3:root").unwrap();
        let old = "2026-05-01T00:00:00Z".parse().unwrap();
        let loss = LossSet {
            root: session.clone(),
            source: "source".into(),
            incarnation: SourceIncarnation::new("generation".into()),
            realization: RealizationId::new("evaluated".into()),
            members: vec![LossMember {
                session,
                project_id: Some("project".into()),
                kind: LossKind::ThreadDeletion,
                finished_at: Some(old),
                latest_activity: Some(old),
                quiet: Some(true),
                pinned: Some(false),
                parent_dependency: ParentDependency::Independent,
                provenance: ConversationProvenance::AutomationOnly,
                dialogue: None,
                execution: ExecutionRevision::new("execution".into()),
            }],
        };
        let extraction = BehavioralCompletion::Completed {
            coverage: _eligibility::coverage(std::path::Path::new("/test/home"), &loss),
            reference: "owner-receipt".into(),
            facts: ExtractionFacts::ExaminedEmpty,
        };
        Intent {
            command: PurgeCommand {
                id: PurgeCommandId::parse("fixed-command").unwrap(),
                observed: loss,
            },
            evidence: Release {
                captures: BTreeMap::new(),
                extraction,
            },
            phase,
        }
    }
    #[test]
    fn only_a_confirmed_before_frame_outcome_releases_retry_state() {
        assert_eq!(
            transition(&intent(Phase::Prepared), &PurgeOutcome::Unsubmitted, false),
            (Phase::Unsubmitted, Outcome::Unsubmitted)
        );
        assert_eq!(
            transition(&intent(Phase::Prepared), &PurgeOutcome::Uncertain, false),
            (Phase::Uncertain, Outcome::Uncertain)
        );
        assert_eq!(
            transition(&intent(Phase::Uncertain), &PurgeOutcome::Absent, true),
            (Phase::Uncertain, Outcome::Uncertain)
        );
        assert_eq!(
            transition(&intent(Phase::Accepted), &PurgeOutcome::Unsubmitted, true),
            (Phase::Accepted, Outcome::Uncertain)
        );
        assert_eq!(
            transition(&intent(Phase::DeletedFailed), &PurgeOutcome::Accepted, true),
            (
                Phase::DeletedFailed,
                Outcome::Deleted {
                    cleanup: Cleanup::Failed
                }
            )
        );
    }
    #[test]
    fn acceptance_and_tombstones_do_not_mean_content_cleanup_completed() {
        let intent = intent(Phase::Accepted);
        let affected = vec![intent.command.observed.root.clone()];
        assert_eq!(
            transition(&intent, &PurgeOutcome::Accepted, true),
            (Phase::Accepted, Outcome::Accepted)
        );
        assert_eq!(
            transition(
                &intent,
                &PurgeOutcome::Deleted {
                    affected: affected.clone(),
                    cleanup: Cleanup::Pending
                },
                true
            ),
            (
                Phase::DeletedPending,
                Outcome::Deleted {
                    cleanup: Cleanup::Pending
                }
            )
        );
        assert_eq!(
            transition(
                &intent,
                &PurgeOutcome::Deleted {
                    affected: affected.clone(),
                    cleanup: Cleanup::Failed
                },
                true
            ),
            (
                Phase::DeletedFailed,
                Outcome::Deleted {
                    cleanup: Cleanup::Failed
                }
            )
        );
        assert_eq!(
            transition(
                &intent,
                &PurgeOutcome::Deleted {
                    affected,
                    cleanup: Cleanup::Completed
                },
                true
            ),
            (
                Phase::Completed,
                Outcome::Deleted {
                    cleanup: Cleanup::Completed
                }
            )
        );
        assert_eq!(
            transition(
                &intent,
                &PurgeOutcome::Deleted {
                    affected: vec![],
                    cleanup: Cleanup::Completed
                },
                true
            ),
            (Phase::Accepted, Outcome::Uncertain)
        );
    }
}
