//! Capture- and extraction-guarded retention settled from native deletion records.
//!
//! Pass outcomes stay ephemeral: kept in memory across passes within a runner
//! session ([`Reported`]) and emitted via structured tracing logs, with no
//! persisted retention database or lock file.
mod _eligibility;

use crate::{
    history::{Capture, SelectionRevision},
    interfaces::{ColdMembership, ProjectRef, RunnerWiring},
    runtime::{
        RuntimeAdapter,
        purge::{
            Cleanup, Deletion, InventoryThread, LossSet, OutstandingCleanup, PurgeCleanup,
            PurgeCommandId, PurgeInventory, PurgeObservation, PurgeOutcome, PurgeUnsupported,
        },
    },
    state::RunnerState,
};
pub use _eligibility::Deferral;
use _eligibility::{DialogueEvidence, Evidence};
use instrukt_core::{
    config::{Admitted, Env},
    home::Home,
    ids::{ProjectSlug, RuntimeName, SessionRef},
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
const OUTCOME_EVENT: &str = "thread_retention_outcome";
const PASS_BUDGET: Duration = Duration::from_secs(120);

#[derive(Debug, thiserror::Error)]
pub enum RetentionError {
    #[error(transparent)]
    Admission(#[from] instrukt_core::config::AdmissionError),
    #[error("retention state needs a compatible owner build")]
    StorageShape,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<PurgeCommandId>,
    pub outcome: Outcome,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub at: Timestamp,
    pub outcomes: Vec<Entry>,
    pub cleanup: Option<OutstandingCleanup>,
}
impl Report {
    fn push(
        &mut self,
        session: Option<SessionRef>,
        command: Option<PurgeCommandId>,
        outcome: Outcome,
    ) {
        if self.outcomes.len() < REPORT_ENTRIES {
            self.outcomes.push(Entry {
                session,
                command,
                outcome,
            });
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Subject {
    Pass,
    Cleanup,
    Session(SessionRef),
}

/// Ephemeral in-memory state across passes within a runner session: suppresses
/// duplicate structured-log outcomes and tracks cleanup-pending roots for
/// settlement re-observation on the next pass.
#[derive(Debug, Default)]
pub struct Reported {
    last: BTreeMap<Subject, String>,
    previous: Option<Report>,
}
impl Reported {
    fn publish(&mut self, report: Report) {
        for entry in &report.outcomes {
            if self.last.get(&subject(entry)) != Some(&format!("{:?}", entry.outcome)) {
                if matches!(
                    entry.outcome,
                    Outcome::Rejected
                        | Outcome::Deleted {
                            cleanup: Cleanup::Failed
                        }
                ) {
                    tracing::warn!(event=OUTCOME_EVENT,session=?entry.session,command=?entry.command,outcome=?entry.outcome);
                } else {
                    tracing::info!(event=OUTCOME_EVENT,session=?entry.session,command=?entry.command,outcome=?entry.outcome);
                }
            }
        }
        let current = causes(&report);
        if self.last.get(&Subject::Cleanup) != current.get(&Subject::Cleanup) {
            tracing::info!(event="thread_retention_cleanup",counts=?report.cleanup.as_ref().map(|cleanup| (cleanup.in_progress.len(), cleanup.complete, cleanup.held.count, cleanup.failed.count)));
        }
        self.last = current;
        self.previous = Some(report);
    }
}
fn subject(entry: &Entry) -> Subject {
    match &entry.session {
        Some(session) => Subject::Session(session.clone()),
        None => Subject::Pass,
    }
}

fn causes(report: &Report) -> BTreeMap<Subject, String> {
    let mut causes: BTreeMap<_, _> = report
        .outcomes
        .iter()
        .map(|entry| (subject(entry), format!("{:?}", entry.outcome)))
        .collect();
    causes.insert(
        Subject::Cleanup,
        format!(
            "{:?}",
            report.cleanup.as_ref().map(|cleanup| (
                cleanup.in_progress.len(),
                cleanup.complete,
                cleanup.held.count,
                cleanup.failed.count
            ))
        ),
    );
    causes
}

#[derive(Serialize)]
pub struct Status {
    pub enabled: Option<bool>,
}
pub fn status(home: &Home) -> Status {
    let enabled = match Admitted::load(home) {
        Ok(candidate) => Some(candidate.generation.thread_retention().is_some()),
        Err(error) => {
            tracing::warn!(event="thread_retention_admission_unavailable",%error);
            None
        }
    };
    Status { enabled }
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
        let result = self.execute(now, reported.previous.as_ref());
        match result {
            Ok(report) => {
                reported.publish(report);
                crate::state::worker_state(&self.home, "thread-retention", None);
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
    fn execute(&self, now: Timestamp, previous: Option<&Report>) -> Result<Report, RetentionError> {
        let deadline = Instant::now() + PASS_BUDGET;
        let mut report = Report {
            at: now,
            outcomes: Vec::new(),
            cleanup: None,
        };
        let runtime = Admitted::load(&self.home.opened(instrukt_core::home::Opening::Quiet))?
            .generation
            .global()
            .runner_runtime()
            .map_err(|_| RetentionError::StorageShape)?
            .name()
            .to_owned();
        match self
            .adapter(&runtime)
            .and_then(|adapter| adapter.purge_capability()?.outstanding(OUTSTANDING))
        {
            Ok(PurgeCleanup::Observed(cleanup)) => {
                for deletion in cleanup
                    .in_progress
                    .iter()
                    .chain(&cleanup.held.sample)
                    .chain(&cleanup.failed.sample)
                {
                    report_deletion(&mut report, deletion);
                }
                report.cleanup = Some(cleanup);
            }
            Ok(PurgeCleanup::Unsupported(reason)) => {
                report.push(None, None, Outcome::Unsupported { reason });
                return Ok(report);
            }
            Err(crate::runtime::RuntimeError::MissingCapability { .. }) => {
                report.push(
                    None,
                    None,
                    Outcome::Unsupported {
                        reason: PurgeUnsupported::MissingCapability,
                    },
                );
                return Ok(report);
            }
            Err(error) => tracing::warn!(event="thread_retention_cleanup_unavailable",%error),
        }
        if let Some(previous) = previous {
            let roots = previous
                .outcomes
                .iter()
                .filter(|entry| {
                    matches!(
                        entry.outcome,
                        Outcome::Accepted
                            | Outcome::Uncertain
                            | Outcome::Deleted {
                                cleanup: Cleanup::InProgress | Cleanup::Held | Cleanup::Failed
                            }
                    )
                })
                .filter_map(|entry| {
                    entry
                        .session
                        .clone()
                        .map(|session| (session, entry.command.clone()))
                })
                .collect::<BTreeMap<_, _>>();
            for (root, command) in roots {
                if Instant::now() >= deadline {
                    break;
                }
                if report
                    .outcomes
                    .iter()
                    .any(|entry| entry.session.as_ref() == Some(&root))
                {
                    continue;
                }
                match self.observe(&root, now) {
                    Ok(PurgeObservation::Observed(_)) => {}
                    Ok(observation) => report_observation(&mut report, root, observation),
                    Err(error) => {
                        tracing::warn!(event="thread_retention_settlement_unavailable",%root,%error);
                        report.push(Some(root), command, Outcome::Uncertain);
                    }
                }
            }
        }
        if cleanup_defers(report.cleanup.as_ref()) {
            report.push(
                None,
                None,
                Outcome::Deferred {
                    cause: Deferral::OutstandingLimit,
                },
            );
            return Ok(report);
        }
        let initial = match self.inventory(now, &mut report, deadline) {
            Ok(facts) => facts,
            Err(outcome) => {
                report.push(None, None, outcome);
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
        let mut covered = BTreeSet::new();
        let mut attempts = 0;
        let mut admitted = report
            .cleanup
            .as_ref()
            .map_or(0, |cleanup| cleanup.in_progress.len());
        for candidate in candidates.into_iter().take(OBSERVATIONS) {
            if attempts >= ATTEMPTS || Instant::now() >= deadline {
                break;
            }
            if covered.contains(&candidate.session) {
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
                Ok(observation) => {
                    report_observation(&mut report, root, observation);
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
            // Most candidates are kept, and what this pass already read says so.
            // Only a thread about to be deleted needs its owners' answers of
            // this moment.
            let authorized = authorize(
                &initial,
                || self.inventory(now, &mut report, deadline),
                |facts| self.judge(&loss, facts, &covered),
            );
            if let Err(outcome) = authorized {
                report.push(Some(root), None, outcome);
                continue;
            }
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
            let command =
                PurgeCommandId::derive(&loss).map_err(|_| RetentionError::StorageShape)?;
            covered.extend(loss.members.iter().map(|member| member.session.clone()));
            attempts += 1;
            let outcome = match self
                .adapter(root.runtime.as_str())
                .and_then(|adapter| adapter.purge_capability()?.submit(&loss, &command, now))
            {
                Ok(outcome) => submission_outcome(outcome),
                Err(error) => {
                    tracing::warn!(event="thread_retention_submission_uncertain",command=%command.as_str(),%error);
                    Outcome::Uncertain
                }
            };
            if matches!(
                outcome,
                Outcome::Accepted
                    | Outcome::Uncertain
                    | Outcome::Deleted {
                        cleanup: Cleanup::InProgress
                    }
            ) {
                admitted += 1;
            }
            report.push(Some(root), Some(command), outcome);
        }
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
    fn inventory(
        &self,
        now: Timestamp,
        report: &mut Report,
        deadline: Instant,
    ) -> Result<Facts, Outcome> {
        let candidate = Admitted::load(&self.home.opened(instrukt_core::home::Opening::Quiet))
            .map_err(|error| {
                tracing::warn!(event="thread_retention_admission_unavailable",%error);
                Outcome::Deferred {
                    cause: Deferral::Unavailable,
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
            &RunnerState::new(&self.home.opened(instrukt_core::home::Opening::Quiet)),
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
            runtime: RuntimeName::parse(runtime.name()).map_err(|_| Outcome::Deferred {
                cause: Deferral::Unavailable,
            })?,
        })
    }
    /// Whether `facts` release `loss`, none of it covered by a deletion this
    /// pass already submitted.
    fn judge(
        &self,
        loss: &LossSet,
        facts: &Facts,
        covered: &BTreeSet<SessionRef>,
    ) -> Result<(), Outcome> {
        if loss.members.is_empty() || loss.members.len() > _eligibility::MAX_LOSS_MEMBERS {
            return Err(Outcome::Deferred {
                cause: Deferral::WorkBudget,
            });
        }
        if loss
            .members
            .iter()
            .any(|member| covered.contains(&member.session))
        {
            return Err(Outcome::Deferred {
                cause: Deferral::Protected,
            });
        }
        if loss.root.runtime != facts.runtime {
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
        .map(|_| ())
        .map_err(|cause| Outcome::Deferred { cause })
    }
}

/// Judges a deletion on the facts already `known`, and once more on facts read
/// `fresh` when those would release it.
fn authorize<F, E>(
    known: &F,
    fresh: impl FnOnce() -> Result<F, E>,
    judge: impl Fn(&F) -> Result<(), E>,
) -> Result<(), E> {
    judge(known)?;
    judge(&fresh()?)
}

struct Facts {
    inventory: BTreeMap<SessionRef, ProjectSlug>,
    entries: BTreeMap<SessionRef, InventoryThread>,
    protected: BTreeSet<SessionRef>,
    membership: Arc<dyn ColdMembership>,
    cutoff: Timestamp,
    runtime: RuntimeName,
}

fn cleanup_defers(cleanup: Option<&OutstandingCleanup>) -> bool {
    cleanup.is_none_or(|cleanup| !cleanup.complete || cleanup.in_progress.len() >= OUTSTANDING)
}

fn report_deletion(report: &mut Report, deletion: &Deletion) {
    report.push(
        Some(deletion.root.clone()),
        Some(deletion.command.clone()),
        Outcome::Deleted {
            cleanup: deletion.cleanup,
        },
    );
}

fn report_observation(report: &mut Report, root: SessionRef, observation: PurgeObservation) {
    match observation {
        PurgeObservation::Deleted(deletion) => report_deletion(report, &deletion),
        PurgeObservation::ExternallyAbsent => {
            report.push(Some(root), None, Outcome::ExternallyAbsent)
        }
        PurgeObservation::Unsupported(reason) => {
            report.push(Some(root), None, Outcome::Unsupported { reason })
        }
        PurgeObservation::Observed(_) => report.push(Some(root), None, Outcome::Changed),
    }
}

fn submission_outcome(outcome: PurgeOutcome) -> Outcome {
    match outcome {
        PurgeOutcome::Unsupported { reason } => Outcome::Unsupported { reason },
        PurgeOutcome::Changed => Outcome::Changed,
        PurgeOutcome::ExternallyAbsent => Outcome::ExternallyAbsent,
        PurgeOutcome::Unsubmitted => Outcome::Unsubmitted,
        PurgeOutcome::Accepted => Outcome::Accepted,
        PurgeOutcome::Uncertain => Outcome::Uncertain,
        PurgeOutcome::Rejected => Outcome::Rejected,
        PurgeOutcome::Deleted(deletion) => Outcome::Deleted {
            cleanup: deletion.cleanup,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{OUTSTANDING, Outcome, Report, cleanup_defers, report_observation};
    use instrukt_core::ids::SessionRef;
    use instrukt_runtime::purge::{
        Cleanup, CleanupCount, Deletion, OutstandingCleanup, PurgeCommandId, PurgeObservation,
        PurgeSource, RealizationId,
    };
    use jiff::Timestamp;

    fn source() -> PurgeSource {
        PurgeSource {
            source: "source".into(),
            incarnation: instrukt_runtime::cold_text::SourceIncarnation::new("generation".into()),
            realization: RealizationId::new("realization".into()),
        }
    }
    fn cleanup() -> OutstandingCleanup {
        OutstandingCleanup::empty(source())
    }
    fn deletion(cleanup: Cleanup) -> Deletion {
        let root = SessionRef::parse("t3:root").unwrap();
        Deletion {
            source: source(),
            root: root.clone(),
            command: PurgeCommandId::parse("command").unwrap(),
            affected: vec![root],
            cleanup,
        }
    }
    fn report() -> Report {
        Report {
            at: Timestamp::UNIX_EPOCH,
            outcomes: Vec::new(),
            cleanup: None,
        }
    }

    /// Judges a thread that is kept while its owners name it.
    fn unprotected(protected: &bool) -> Result<(), &'static str> {
        if *protected { Err("protected") } else { Ok(()) }
    }
    #[test]
    fn a_thread_protected_since_the_pass_began_is_not_deleted() {
        assert_eq!(
            super::authorize(&false, || Ok(true), unprotected),
            Err("protected")
        );
        assert_eq!(super::authorize(&false, || Ok(false), unprotected), Ok(()));
    }
    #[test]
    fn a_kept_thread_asks_its_owners_nothing_more() {
        assert_eq!(
            super::authorize(&true, || Err("asked again"), unprotected),
            Err("protected")
        );
    }

    #[test]
    fn in_progress_at_the_bound_defers_new_deletion() {
        let cleanup = OutstandingCleanup {
            in_progress: vec![deletion(Cleanup::InProgress); OUTSTANDING],
            complete: true,
            ..cleanup()
        };
        assert!(cleanup_defers(Some(&cleanup)));
    }
    #[test]
    fn unknown_cleanup_counts_defer_new_deletion() {
        assert!(cleanup_defers(None));
        let mut incomplete = cleanup();
        incomplete.complete = false;
        assert!(cleanup_defers(Some(&incomplete)));
    }
    #[test]
    fn dependency_held_and_failed_cleanup_do_not_block_new_deletion() {
        let cleanup = OutstandingCleanup {
            complete: true,
            held: CleanupCount {
                count: OUTSTANDING,
                sample: vec![deletion(Cleanup::Held)],
            },
            failed: CleanupCount {
                count: OUTSTANDING,
                sample: vec![deletion(Cleanup::Failed)],
            },
            ..cleanup()
        };
        assert!(!cleanup_defers(Some(&cleanup)));
        let mut report = report();
        super::report_deletion(&mut report, &cleanup.held.sample[0]);
        super::report_deletion(&mut report, &cleanup.failed.sample[0]);
        assert!(matches!(
            report.outcomes[0].outcome,
            Outcome::Deleted {
                cleanup: Cleanup::Held
            }
        ));
        assert!(matches!(
            report.outcomes[1].outcome,
            Outcome::Deleted {
                cleanup: Cleanup::Failed
            }
        ));
    }
    #[test]
    fn an_external_tombstone_is_never_a_retention_deletion() {
        let mut report = report();
        report_observation(
            &mut report,
            SessionRef::parse("t3:root").unwrap(),
            PurgeObservation::ExternallyAbsent,
        );
        assert_eq!(report.outcomes[0].outcome, Outcome::ExternallyAbsent);
        assert!(report.outcomes[0].command.is_none());
    }
}
