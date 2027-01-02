//! What a next step waits for on GitHub, which the runner service asks about
//! at every round (`project/instrukt/spec/feature/runner/event-activation`,
//! Awaited reads). Which commits it asks about is decided from what earlier
//! reads left in the state database.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::ids::{CommitSha, ProjectSlug};
use jiff::{SignedDuration, Timestamp};

use super::_dependency_updates::{
    DependencyEmitInput, DependencyPullsTarget, PullsAsked, PullsFetch, emit_dependency_updates,
    fetch_pulls,
};
use super::_github_pass::{CandidateObservation, PassRuntime, RoundTrigger};
use super::{Considered, RunnerContext};
use crate::ci::{self, CandidateChecks, CiState, ReviewGate, ReviewerIdentity};
use crate::state::{ReadSubjectKind, RunnerState, head_first_read};

/// How long the candidate's CI is asked about after its commit was first
/// read: as long as a job on a GitHub-hosted runner may run.
pub(crate) const CANDIDATE_BOUND: SignedDuration = SignedDuration::from_hours(6);

/// How long canonical main's CI is asked about after its commit was first
/// read.
pub(crate) const CANONICAL_BOUND: SignedDuration = SignedDuration::from_hours(1);

/// What the service's round asks GitHub about because a next step waits for
/// it (`event-activation`, Awaited reads).
#[derive(Default)]
pub(super) struct Awaited {
    /// The commits whose CI the round reads with what else it owes.
    pub(super) commits: BTreeSet<CommitSha>,
    /// Whether the open pull requests were listed just now.
    pub(super) listed: bool,
}

/// Lists the open pull requests a next step waits for and names the commits
/// whose CI one waits for. A listing that fails leaves the round as it would
/// have been without it: what this computer knows is still acted on.
pub(super) fn ask_awaited(
    cx: &RunnerContext<'_>,
    runtime: &PassRuntime<'_>,
    considered: &Considered,
    candidate_obs: &CandidateObservation<'_>,
    target: &DependencyPullsTarget<'_>,
    dependencies: &[(String, CommitSha)],
    trigger: &mut RoundTrigger<'_>,
) -> Awaited {
    let PassRuntime {
        state,
        log,
        gate,
        clock,
        ..
    } = *runtime;
    let project = target.project;
    let now = log.now();
    if trigger.sweep {
        trigger.owed.ci_refused = false;
        trigger.owed.listing_refused = false;
    }
    let steps_back = || {
        gate.waiting(&ci::source_gate_key(project)).is_some()
            || gate
                .waiting(&ci::awaited_gate_key(target.repository))
                .is_some()
    };
    if !trigger.service || trigger.sweep || steps_back() {
        return Awaited::default();
    }
    let port = cx
        .wiring
        .review
        .as_ref()
        .filter(|_| considered.review && !trigger.owed.review_readiness_unmet);
    let reviewer = match port.map(|port| port.identities()).transpose() {
        Ok(identities) => identities.map(|identities| ReviewerIdentity {
            bot: identities.reviewer,
            app_id: identities.reviewer_app_id,
        }),
        Err(error) => {
            tracing::warn!(event = "review_identities_unreadable", project = %project, error = %error);
            return Awaited::default();
        }
    };

    let listed_anyway = !trigger.notices.pull_requests.is_empty()
        || trigger.owed.review_listing
        || trigger.owed.dependency_listing;
    let asked = if port.is_some() {
        Some(PullsAsked::ForReview)
    } else {
        (!dependencies.is_empty()).then_some(PullsAsked::ForDependencies)
    };
    let mut listed = false;
    if let Some(asked) = asked
        && !listed_anyway
        && !trigger.owed.listing_refused
    {
        match fetch_pulls(cx, state, target, asked, gate, clock, now) {
            PullsFetch::Fetched(pulls) => {
                listed = true;
                emit_dependency_updates(
                    state,
                    log,
                    &DependencyEmitInput {
                        target: *target,
                        deps: dependencies,
                        ci_results: &BTreeMap::new(),
                        reviewer_bot: reviewer.as_ref().map(|reviewer| &reviewer.bot),
                        pulls: Some(&pulls),
                        pulls_refreshed: true,
                        sweep: false,
                        now,
                    },
                );
            }
            PullsFetch::Refused => trigger.owed.listing_refused = true,
            PullsFetch::Transient => {}
        }
    }

    // What the listing was answered may already ask the rest to step back.
    if trigger.owed.ci_refused || steps_back() {
        return Awaited {
            listed,
            ..Awaited::default()
        };
    }
    let observed = candidate_obs.observed;
    let needs_work = match port.zip(observed.candidate.as_ref()) {
        Some((port, candidate)) => match port.needs_work(project, candidate) {
            Ok(needs_work) => needs_work,
            Err(error) => {
                tracing::warn!(event = "review_verdict_unreadable", project = %project, error = %error);
                false
            }
        },
        None => false,
    };
    let commits = commits(
        &Awaiting {
            state,
            project,
            api_url: target.api_url,
            repository: target.repository,
            canonical_branch: &observed.canonical_branch,
            candidate: observed.candidate.as_ref(),
            canonical: observed.remote_main.as_ref(),
            reviewer: reviewer.as_ref(),
            review: ReviewGate {
                gate_hold: candidate_obs.gate_hold,
                automatic_review: port.is_some(),
                needs_work,
                status: None,
            },
        },
        now,
    );
    Awaited { commits, listed }
}

/// The project's heads and what is known of them.
struct Awaiting<'a> {
    state: &'a RunnerState,
    project: &'a ProjectSlug,
    api_url: &'a str,
    repository: &'a str,
    canonical_branch: &'a str,
    candidate: Option<&'a CommitSha>,
    canonical: Option<&'a CommitSha>,
    /// The reviewer identity where automatic review is admitted.
    reviewer: Option<&'a ReviewerIdentity>,
    /// What this computer itself holds the candidate by; the review status
    /// comes from the kept answers.
    review: ReviewGate,
}

/// The commits whose CI the service asks about at `now`. A head never read
/// before is not among them: Git observation already has it read.
fn commits(awaiting: &Awaiting<'_>, now: Timestamp) -> BTreeSet<CommitSha> {
    let asked = |kind, head: Option<&CommitSha>, bound| {
        let head = head?;
        let (read, since) = head_first_read(awaiting.state, awaiting.project, kind)
            .unwrap_or_else(|error| {
                tracing::warn!(event = "read_heads_unreadable", project = %awaiting.project, %error);
                None
            })?;
        (read == *head && now.duration_since(since) < bound).then_some(read)
    };
    let canonical_state = || {
        kept(ci::cached_commit_checks(
            awaiting.state,
            awaiting.project,
            awaiting.api_url,
            awaiting.repository,
            awaiting.canonical?,
            awaiting.reviewer.map(|reviewer| &reviewer.bot),
        ))
        .map(|checks| checks.state)
    };
    let mut commits = BTreeSet::new();
    if let Some(head) = asked(
        ReadSubjectKind::Canonical,
        awaiting.canonical,
        CANONICAL_BOUND,
    ) && canonical_state().is_none_or(|state| state.completed().is_none())
    {
        commits.insert(head);
    }
    if let Some(head) = asked(
        ReadSubjectKind::Candidate,
        awaiting.candidate,
        CANDIDATE_BOUND,
    ) {
        let answered = kept(ci::cached_candidate_checks(
            awaiting.state,
            awaiting.project,
            awaiting.api_url,
            awaiting.repository,
            &head,
            awaiting.canonical_branch,
            awaiting.reviewer,
        ));
        if answered
            .is_none_or(|known| waits_for_github(&known, canonical_state(), &awaiting.review))
        {
            commits.insert(head);
        }
    }
    commits
}

/// Whether the candidate has no result and an answer from GitHub could give
/// it one. A candidate that only an owner's approval still holds waits for
/// nothing GitHub can say.
fn waits_for_github(
    known: &CandidateChecks,
    canonical: Option<CiState>,
    review: &ReviewGate,
) -> bool {
    let result = |gate_hold| {
        ci::candidate_result(
            known.checks.state,
            canonical,
            Some(&ReviewGate {
                gate_hold,
                status: known.checks.review_status.clone(),
                ..review.clone()
            }),
            known.requirements,
        )
    };
    result(review.gate_hold).is_none() && result(None).is_none()
}

/// A kept answer that cannot be read is asked for again.
fn kept<T>(read: Result<Option<T>, ci::CiError>) -> Option<T> {
    read.unwrap_or_else(|error| {
        tracing::warn!(event = "ci_cached_checks_unreadable", %error);
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci::{CandidateRequirements, CommitChecks};
    use crate::events::GateHoldCause;
    use crate::runner::ProjectOwedSources;
    use crate::state::record_read_heads;
    use crate::validators::{CachedValidator, RequestValidators};
    use instrukt_core::home::Home;

    const API: &str = "https://github.example";
    const REPOSITORY: &str = "acme/demo";

    fn sha(ch: char) -> CommitSha {
        CommitSha::parse(&ch.to_string().repeat(40)).unwrap()
    }

    fn known(state: CiState, requirements: CandidateRequirements) -> CandidateChecks {
        CandidateChecks {
            checks: CommitChecks {
                state,
                failed_checks: Vec::new(),
                failed_statuses: Vec::new(),
                has_running_checks: false,
                review_status: None,
            },
            requirements,
        }
    }

    #[test]
    fn a_green_candidate_whose_required_check_is_missing_still_waits_for_github() {
        assert!(waits_for_github(
            &known(CiState::Green, CandidateRequirements::Unsatisfied),
            Some(CiState::Green),
            &ReviewGate::default(),
        ));
    }

    #[test]
    fn a_candidate_that_carries_no_review_status_yet_waits_for_github() {
        assert!(waits_for_github(
            &known(CiState::Green, CandidateRequirements::Satisfied),
            Some(CiState::Green),
            &ReviewGate {
                automatic_review: true,
                ..ReviewGate::default()
            },
        ));
    }

    #[test]
    fn a_candidate_only_an_owner_holds_waits_for_nothing_github_can_say() {
        let owner_held = ReviewGate {
            gate_hold: Some(GateHoldCause::OwnerGate),
            ..ReviewGate::default()
        };
        assert!(!waits_for_github(
            &known(CiState::Green, CandidateRequirements::Satisfied),
            Some(CiState::Green),
            &owner_held,
        ));
        assert!(waits_for_github(
            &known(CiState::Pending, CandidateRequirements::Unsatisfied),
            Some(CiState::Green),
            &owner_held,
        ));
    }

    #[test]
    fn a_failed_read_that_was_only_awaited_is_not_owed_to_the_next_round() {
        let mut owed = ProjectOwedSources::default();
        owed.owe_ci(
            BTreeSet::from([sha('a'), sha('c')]),
            &BTreeSet::from([sha('c')]),
        );
        assert_eq!(owed.ci_commits, BTreeSet::from([sha('a')]));
    }

    #[test]
    fn a_passing_failure_does_not_lift_a_refusal() {
        let mut owed = ProjectOwedSources::default();
        owed.ci_failed(false);
        assert!(!owed.ci_refused);
        owed.ci_failed(true);
        owed.ci_failed(false);
        assert!(owed.ci_refused);
    }

    /// A candidate and a canonical head that were first read at noon, each
    /// with one check still running.
    fn both_running(home: &Home, project: &ProjectSlug, noon: Timestamp) -> RunnerState {
        let state = RunnerState::new(home);
        record_read_heads(
            &state,
            project,
            &[
                (ReadSubjectKind::Candidate, "", &sha('c')),
                (ReadSubjectKind::Canonical, "", &sha('a')),
            ],
            noon,
        )
        .unwrap();
        let running = r#"{"total_count":1,"check_runs":[{"id":1,"name":"ci","status":"in_progress","conclusion":null}]}"#;
        let answers = [
            (sha('c'), "statuses?per_page=100&page=1", "[]"),
            (sha('c'), "check-runs", running),
            (sha('a'), "status", r#"{"state":"pending","statuses":[]}"#),
            (sha('a'), "check-runs", running),
        ]
        .map(|(commit, page, body)| {
            (
                format!("{API}/repos/{REPOSITORY}/commits/{commit}/{page}"),
                Some(CachedValidator {
                    etag: "\"kept\"".into(),
                    body: body.into(),
                }),
            )
        });
        RequestValidators::new(state.clone())
            .save(project, &answers.into())
            .unwrap();
        state
    }

    #[test]
    fn main_is_asked_about_for_an_hour_and_a_candidate_for_six() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo").unwrap();
        let noon: Timestamp = "2030-01-10T12:00:00Z".parse().unwrap();
        let state = both_running(&home, &project, noon);
        let (candidate, canonical) = (sha('c'), sha('a'));
        let asked_after = |minutes| {
            commits(
                &Awaiting {
                    state: &state,
                    project: &project,
                    api_url: API,
                    repository: REPOSITORY,
                    canonical_branch: "main",
                    candidate: Some(&candidate),
                    canonical: Some(&canonical),
                    reviewer: None,
                    review: ReviewGate::default(),
                },
                noon + SignedDuration::from_mins(minutes),
            )
        };
        let both = BTreeSet::from([candidate.clone(), canonical.clone()]);
        assert_eq!(asked_after(59), both);
        assert_eq!(asked_after(60), BTreeSet::from([candidate.clone()]));
        assert_eq!(asked_after(359), BTreeSet::from([candidate.clone()]));
        assert_eq!(asked_after(360), BTreeSet::new());
    }
}
