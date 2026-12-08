//! Maintenance attention: turning stuck mechanical upkeep into local
//! `delivery: state` platform lifecycle facts (`instrukt.upkeep.<area>.{stalled,recovered}`)
//! (`project/instrukt/spec/feature/runner/maintenance-attention`).

mod _areas;
mod _checkout;
mod _events;

use instrukt_core::config::Configuration;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use jiff::Timestamp;

use crate::event_log::{self, LastStanding};
use crate::events::{EmissionContext, EventHomeOwner, EventRef, occurrence_id};
use crate::state::RunnerState;
use crate::transport::EventScope;

pub use _areas::{
    classify_backup, classify_graph_handoff, classify_proposals, classify_publication,
    classify_reclamation, classify_review_readiness, classify_self_update, observe_installation,
    observe_project_hooks, observe_proposals, observe_reclamation, observe_review_readiness,
};
pub use _checkout::{
    checkout_stuck_state, observe_checkout_remote_defect, observe_checkout_sync_error,
    remote_holds_paths, unique_local_commits,
};

pub use _events::{
    BackupObstructionStanding, BackupStalled, CheckoutRefusal, CheckoutStalled,
    GraphHandoffStalled, InstallUpkeepRecovered, ProjectUpkeepRecovered, ProposalBlockCause,
    ProposalBlockedItem, ProposalsStalled, PublicationOutcome, PublicationStalled,
    ReclamationCause, ReclamationOwedItem, ReclamationStalled, ReviewReadinessStalled,
    SelfUpdateStage, SelfUpdateStalled, UpkeepArea, UpkeepFact, declarations,
};

/// Observation of one upkeep area on a wake or pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpkeepObservation {
    /// Upkeep proceeded or holds no obstruction.
    Clear,
    /// Upkeep is obstructed with `stuck_state` identity and typed stalled payload.
    Stuck {
        stuck_state: String,
        fact: Box<UpkeepFact>,
    },
}

impl UpkeepObservation {
    pub fn stuck(stuck_state: String, fact: UpkeepFact) -> Self {
        Self::Stuck {
            stuck_state,
            fact: Box::new(fact),
        }
    }
}

/// Decision produced by comparing an [`UpkeepObservation`] against the area's
/// [`LastStanding`] in the event log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition {
    None,
    Emit {
        fact: Box<UpkeepFact>,
        occurrence_id: String,
    },
}

/// Whether a recorded transition waits for the active wake's publish+drain or
/// announces immediately (used by post-wake deferred passes such as reclamation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnouncePolicy {
    DeferToWake,
    AnnounceNow,
}

/// Shared per-wake evaluation context for maintenance attention.
#[derive(Debug, Clone, Copy)]
pub struct EvalContext<'a> {
    pub home: &'a Home,
    pub state: &'a RunnerState,
    pub runtime_active: bool,
    pub now: Timestamp,
    pub announce: AnnouncePolicy,
}

impl<'a> EvalContext<'a> {
    pub fn new(
        home: &'a Home,
        state: &'a RunnerState,
        config: &Configuration,
        now: Timestamp,
        announce: AnnouncePolicy,
    ) -> Self {
        Self {
            home,
            state,
            runtime_active: runtime_gate(config),
            now,
            announce,
        }
    }
}

/// Computes an opaque length-framed digest for a stuck-state identity.
pub fn stuck_state_digest(parts: &[&str]) -> String {
    occurrence_id(parts)
}

/// Whether maintenance attention is active on this computer: strictly gated on
/// `runner.runtime` being configured; unreadable configuration fails closed.
pub fn runtime_gate(config: &Configuration) -> bool {
    match config.runner_runtime_configured() {
        Ok(configured) => configured,
        Err(error) => {
            tracing::warn!(
                event = "maintenance_runtime_config_unreadable",
                error = %error,
                "skipping maintenance attention because runner.runtime could not be read"
            );
            false
        }
    }
}

/// Pure 5-row transition function from `project/instrukt/spec/domain/runner`
/// (*Maintenance attention*): compares `observed` against `last` and derives
/// the predecessor-chained occurrence ID when a transition is owed.
pub fn decide_transition(
    area: UpkeepArea,
    project: Option<&ProjectSlug>,
    subject: &EventRef,
    last: &LastStanding,
    observed: UpkeepObservation,
) -> Transition {
    let subject_text = subject.to_string();
    match (last, observed) {
        (LastStanding::NotStuck { .. }, UpkeepObservation::Clear) => Transition::None,
        (LastStanding::NotStuck { last_id }, UpkeepObservation::Stuck { stuck_state, fact }) => {
            let id = occurrence_id(&[
                area.stalled_type(),
                &subject_text,
                &stuck_state,
                last_id.as_deref().unwrap_or(""),
            ]);
            Transition::Emit {
                fact,
                occurrence_id: id,
            }
        }
        (
            LastStanding::Stuck {
                stuck_state: previous,
                ..
            },
            UpkeepObservation::Stuck { stuck_state, .. },
        ) if previous == &stuck_state => Transition::None,
        (
            LastStanding::Stuck { stalled_id, .. },
            UpkeepObservation::Stuck { stuck_state, fact },
        ) => {
            let id = occurrence_id(&[area.stalled_type(), &subject_text, &stuck_state, stalled_id]);
            Transition::Emit {
                fact,
                occurrence_id: id,
            }
        }
        (
            LastStanding::Stuck {
                stalled_id,
                stuck_state,
            },
            UpkeepObservation::Clear,
        ) => {
            let id = occurrence_id(&[area.recovered_type(), &subject_text, stalled_id]);
            let fact = match project {
                Some(slug) => UpkeepFact::ProjectRecovered {
                    area,
                    payload: ProjectUpkeepRecovered {
                        project: slug.clone(),
                        stuck_state: stuck_state.clone(),
                    },
                },
                None => UpkeepFact::InstallRecovered {
                    area,
                    payload: InstallUpkeepRecovered {
                        stuck_state: stuck_state.clone(),
                    },
                },
            };
            Transition::Emit {
                fact: Box::new(fact),
                occurrence_id: id,
            }
        }
    }
}

/// Evaluates `observed` for `area` against the local event log using `cx`.
/// Returns `true` when a transition fact was appended.
pub fn evaluate(
    cx: &EvalContext<'_>,
    area: UpkeepArea,
    project: Option<&ProjectSlug>,
    observed: UpkeepObservation,
) -> bool {
    if !cx.runtime_active {
        return false;
    }
    let computer = match instrukt_core::machine::machine_id(cx.home) {
        Ok(id) => id,
        Err(error) => {
            tracing::warn!(
                event = "maintenance_machine_id_unavailable",
                area = area.family(),
                error = %error
            );
            return false;
        }
    };
    let subject = match project {
        Some(slug) => _events::project_subject(slug),
        None => _events::install_subject(computer.as_str()),
    };
    let subject = match subject {
        Ok(subject) => subject,
        Err(error) => {
            tracing::warn!(
                event = "maintenance_subject_invalid",
                area = area.family(),
                error = %error
            );
            return false;
        }
    };
    let last = match event_log::latest_upkeep_standing(
        cx.state,
        area.stalled_type(),
        area.recovered_type(),
        project,
        computer.as_str(),
        &subject,
    ) {
        Ok(last) => last,
        Err(error) => {
            tracing::warn!(
                event = "maintenance_standing_unreadable",
                area = area.family(),
                subject = %subject,
                error = %error
            );
            return false;
        }
    };
    let Transition::Emit {
        fact,
        occurrence_id,
    } = decide_transition(area, project, &subject, &last, observed)
    else {
        return false;
    };
    let context = EmissionContext {
        source: computer.to_string(),
        time: cx.now,
        project_owner: if project.is_some() {
            EventHomeOwner::Unresolved
        } else {
            EventHomeOwner::None
        },
        caller_session: None,
    };
    let envelope = match fact.envelope(&context, occurrence_id) {
        Ok(envelope) => envelope,
        Err(error) => {
            tracing::warn!(
                event = "maintenance_envelope_invalid",
                area = area.family(),
                subject = %subject,
                error = %error
            );
            return false;
        }
    };
    if let Err(error) = event_log::record(cx.state, &envelope, EventScope::Local, cx.now) {
        tracing::warn!(
            event = "maintenance_event_record_failed",
            area = area.family(),
            subject = %subject,
            error = %error
        );
        return false;
    }
    if cx.announce == AnnouncePolicy::AnnounceNow {
        crate::transport::announce(cx.home, cx.now);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::ReferenceKind;

    fn slug() -> ProjectSlug {
        ProjectSlug::parse("acme").unwrap()
    }

    fn subject() -> EventRef {
        EventRef::new(ReferenceKind::Project, "acme").unwrap()
    }

    fn stuck_fact(stuck_state: &str) -> UpkeepObservation {
        UpkeepObservation::stuck(
            stuck_state.to_owned(),
            UpkeepFact::ReviewReadinessStalled(ReviewReadinessStalled {
                project: slug(),
                stuck_state: stuck_state.to_owned(),
                finding: "missing app".into(),
            }),
        )
    }

    #[test]
    fn five_row_transition_table_handles_stalled_dedup_change_recovery_and_recurrence() {
        let project = slug();
        let subj = subject();
        let area = UpkeepArea::ReviewReadiness;

        // Row 1: NotStuck + Clear -> None
        assert_eq!(
            decide_transition(
                area,
                Some(&project),
                &subj,
                &LastStanding::NotStuck { last_id: None },
                UpkeepObservation::Clear,
            ),
            Transition::None
        );

        // Row 2: NotStuck + Stuck(A) -> Stalled(id_a1)
        let Transition::Emit {
            fact: _,
            occurrence_id: id_a1,
        } = decide_transition(
            area,
            Some(&project),
            &subj,
            &LastStanding::NotStuck { last_id: None },
            stuck_fact("state-a"),
        )
        else {
            panic!("expected stalled emission");
        };

        // Row 3: Stuck(A) + Stuck(A) -> None
        assert_eq!(
            decide_transition(
                area,
                Some(&project),
                &subj,
                &LastStanding::Stuck {
                    stalled_id: id_a1.clone(),
                    stuck_state: "state-a".into(),
                },
                stuck_fact("state-a"),
            ),
            Transition::None
        );

        // Row 4: Stuck(A) + Stuck(B) -> Stalled(id_b)
        let Transition::Emit {
            occurrence_id: id_b,
            ..
        } = decide_transition(
            area,
            Some(&project),
            &subj,
            &LastStanding::Stuck {
                stalled_id: id_a1.clone(),
                stuck_state: "state-a".into(),
            },
            stuck_fact("state-b"),
        )
        else {
            panic!("expected changed stalled emission");
        };
        assert_ne!(id_a1, id_b);

        // A -> B -> A produces a fresh occurrence ID distinct from id_a1
        let Transition::Emit {
            occurrence_id: id_a2,
            ..
        } = decide_transition(
            area,
            Some(&project),
            &subj,
            &LastStanding::Stuck {
                stalled_id: id_b.clone(),
                stuck_state: "state-b".into(),
            },
            stuck_fact("state-a"),
        )
        else {
            panic!("expected A->B->A stalled emission");
        };
        assert_ne!(id_a1, id_a2);

        // Row 5: Stuck(A) + Clear -> Recovered(id_rec) ending state-a
        let Transition::Emit {
            fact: rec_fact,
            occurrence_id: id_rec,
        } = decide_transition(
            area,
            Some(&project),
            &subj,
            &LastStanding::Stuck {
                stalled_id: id_a2.clone(),
                stuck_state: "state-a".into(),
            },
            UpkeepObservation::Clear,
        )
        else {
            panic!("expected recovered emission");
        };
        assert_eq!(
            *rec_fact,
            UpkeepFact::ProjectRecovered {
                area,
                payload: ProjectUpkeepRecovered {
                    project: project.clone(),
                    stuck_state: "state-a".into(),
                },
            }
        );

        // Recurrence after recovery produces a new occurrence ID chained to id_rec
        let Transition::Emit {
            occurrence_id: id_a3,
            ..
        } = decide_transition(
            area,
            Some(&project),
            &subj,
            &LastStanding::NotStuck {
                last_id: Some(id_rec),
            },
            stuck_fact("state-a"),
        )
        else {
            panic!("expected recurrence stalled emission");
        };
        assert_ne!(id_a1, id_a3);
        assert_ne!(id_a2, id_a3);
    }

    #[test]
    fn install_area_recovery_constructs_install_recovered_fact() {
        let subj = EventRef::new(ReferenceKind::Install, "box-1/instrukt").unwrap();
        let Transition::Emit { fact, .. } = decide_transition(
            UpkeepArea::Backup,
            None,
            &subj,
            &LastStanding::Stuck {
                stalled_id: "stalled-1".into(),
                stuck_state: "stale".into(),
            },
            UpkeepObservation::Clear,
        ) else {
            panic!("expected install recovered emission");
        };
        assert_eq!(
            *fact,
            UpkeepFact::InstallRecovered {
                area: UpkeepArea::Backup,
                payload: InstallUpkeepRecovered {
                    stuck_state: "stale".into(),
                },
            }
        );
    }
}
