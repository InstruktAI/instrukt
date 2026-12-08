//! The project's GitHub pass: CI observation for canonical, candidate and
//! dependency heads, automatic review readiness, and review orchestration.

use instrukt_core::github;
use instrukt_core::ids::CommitSha;
use jiff::Timestamp;

use super::{Considered, RunnerContext};
use crate::ci::{self, CiClient, CiRead};
use crate::event_log::DbEventLog;
use crate::events::Event;
use crate::sources;
use crate::state::RunnerState;

pub(super) struct CandidateObservation<'a> {
    pub(super) observed: &'a sources::MainObservation,
    pub(super) gate_hold: Option<crate::events::GateHoldCause>,
}

/// The project's GitHub pass: canonical, candidate and dependency heads read
/// in one conditional pass, and what they found appended.
pub(super) fn github_pass(
    cx: &RunnerContext<'_>,
    state: &RunnerState,
    log: &DbEventLog,
    considered: &Considered,
    candidate_obs: CandidateObservation<'_>,
    clock: &dyn Fn() -> Timestamp,
    now: Timestamp,
) {
    let observed = candidate_obs.observed;
    let gate_hold = candidate_obs.gate_hold;
    let project = &considered.project;
    // Canonical, candidate and selected dependency heads, and an opted-in
    // project's pull requests, share one conditional pass and the same
    // source deferral and credential boundary.
    let api_url = match github::api_url(cx.home) {
        Ok(url) => url,
        Err(err) => {
            tracing::warn!(event = "github_api_url_unreadable", error = %err);
            return;
        }
    };
    let repository = match github::repository(&considered.config, &api_url, &project.root) {
        Ok(repository) => repository,
        Err(err) => {
            tracing::debug!(event = "ci_repository_unresolved", project = %project.slug, error = %err);
            return;
        }
    };
    match ci::credential_deferral(state, &project.slug, now) {
        Ok(Some(until)) => {
            tracing::debug!(event="ci_app_deferred",project=%project.slug,until=%until);
            return;
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(event="ci_observation_state_failed",error=%error);
            return;
        }
    }
    // An opted-in project's admission is asked once, before CI is read: a
    // project not admitted here has its CI read as one that did not opt in
    // (`layered-configuration`, Automatic review enablement).
    let readiness = match (considered.review, &cx.wiring.review) {
        // Readiness issues credentials, so it reads the clock as CI
        // issuance does: discovery above may have spent seconds.
        (true, Some(port)) => Some(port.readiness(&repository, clock())),
        (true, None) => {
            tracing::warn!(event = "review_unavailable", project = %project.slug, cause = "work's automatic review capability unavailable");
            None
        }
        (false, _) => None,
    };
    ci_read(
        cx,
        state,
        log,
        considered,
        observed,
        readiness.as_ref().is_some_and(gates_ci),
        gate_hold,
        &api_url,
        &repository,
        clock,
        now,
    );
    let maintenance_cx = crate::maintenance::EvalContext::new(
        cx.home,
        state,
        &considered.config,
        now,
        crate::maintenance::AnnouncePolicy::DeferToWake,
    );
    crate::maintenance::observe_review_readiness(
        &maintenance_cx,
        &project.slug,
        readiness.as_ref(),
    );
    match readiness {
        Some(instrukt_core::interfaces::ReviewReadiness::Met { observation }) => {
            crate::review::pass(
                cx,
                state,
                log,
                considered,
                observed.candidate.as_ref(),
                observation.token(),
                &api_url,
                &repository,
                clock,
                now,
            )
        }
        Some(instrukt_core::interfaces::ReviewReadiness::Unmet(finding)) => {
            tracing::warn!(event = "review_readiness_unmet", project = %project.slug, finding = %finding);
        }
        Some(instrukt_core::interfaces::ReviewReadiness::CannotAsk(cause)) => {
            // Recorded after the CI read, which would otherwise clear it.
            if let Err(error) = ci::record_source_cause(state, &project.slug, &cause, clock()) {
                tracing::warn!(event = "ci_observation_state_failed", error = %error);
            }
            tracing::warn!(event = "review_readiness_unavailable", project = %project.slug, cause = %cause);
        }
        None => {}
    }
}

/// Whether the CI read sets the review status apart and holds the candidate
/// for its review: on a project admitted for automatic review, and while
/// GitHub cannot be asked, since admission then waits and nothing completes
/// unreviewed. A project not admitted here has its CI read as before.
fn gates_ci(readiness: &instrukt_core::interfaces::ReviewReadiness) -> bool {
    !matches!(
        readiness,
        instrukt_core::interfaces::ReviewReadiness::Unmet(_)
    )
}

/// The CI read of the GitHub pass: canonical, candidate and selected
/// dependency heads.
#[allow(
    clippy::too_many_arguments,
    reason = "one pass over the project's resolved GitHub source"
)]
fn ci_read(
    cx: &RunnerContext<'_>,
    state: &RunnerState,
    log: &DbEventLog,
    considered: &Considered,
    observed: &sources::MainObservation,
    review_gate: bool,
    gate_hold: Option<crate::events::GateHoldCause>,
    api_url: &str,
    repository: &str,
    clock: &dyn Fn() -> Timestamp,
    now: Timestamp,
) {
    let project = &considered.project;
    let append = |event: &Event| match log.log(event) {
        Ok(_) => true,
        Err(err) => {
            tracing::warn!(event = "event_not_logged", name = event.name(), project = %project.slug, error = %err);
            false
        }
    };
    let candidate = observed.candidate.clone();
    let head = observed.remote_main.clone();
    let dependencies = match considered
        .config
        .dependency_branch_prefixes()
        .map_err(|error| error.to_string())
        .and_then(|prefixes| {
            sources::dependency_heads(&project.root, &prefixes).map_err(|error| error.to_string())
        }) {
        Ok(heads) => heads,
        Err(error) => {
            tracing::warn!(event="dependency_heads_unreadable", project=%project.slug, error=%error);
            // Canonical/candidate CI still progresses when dependency discovery fails.
            Vec::new()
        }
    };
    if candidate.is_none() && head.is_none() && dependencies.is_empty() {
        return;
    }
    let Some(credentials) = &cx.wiring.github_credentials else {
        tracing::warn!(event="ci_app_unavailable",project=%project.slug,cause="work credential capability unavailable");
        return;
    };
    // Issuance dates GitHub's answers from the moment it begins, so it reads
    // the clock then, not when this wake began: discovery above may have
    // spent seconds on the network.
    let credential = match credentials.credential(repository, github::Operation::Observe, clock()) {
        Ok(credential) => credential,
        Err(error) => {
            if let Err(save) = ci::record_credential_failure(state, &project.slug, &error, clock())
            {
                tracing::warn!(event="ci_observation_state_failed",error=%save);
            }
            tracing::warn!(event="ci_app_unavailable",project=%project.slug,error=%error);
            return;
        }
    };
    let mut client = CiClient::new(
        api_url,
        repository,
        credential.token().to_owned(),
        state,
        &project.slug,
    )
    .with_meter(cx.meter);
    // On a project admitted for automatic review, the reviewer bot's review
    // status is no CI result: classification must tell it apart, or the
    // read waits.
    let review = if review_gate {
        let Some(port) = &cx.wiring.review else {
            tracing::warn!(event = "review_unavailable", project = %project.slug, cause = "work's automatic review capability unavailable");
            return;
        };
        match port.identities() {
            Ok(identities) => {
                client = client.with_reviewer(identities.reviewer);
                Some(port)
            }
            Err(error) => {
                tracing::warn!(event = "review_identities_unreadable", project = %project.slug, error = %error);
                return;
            }
        }
    } else {
        None
    };
    let commits: Vec<&CommitSha> = candidate
        .iter()
        .chain(head.iter())
        .chain(dependencies.iter().map(|(_, sha)| sha))
        .collect();
    match client.read(&commits, now) {
        Ok(CiRead::States(states)) => {
            let mut states = states.into_iter();
            let candidate_read = candidate.as_ref().and_then(|_| states.next());
            let candidate_state = candidate_read.as_ref().map(|read| read.state);
            let gate = match (review, candidate.as_ref(), candidate_read.as_ref()) {
                (Some(port), Some(candidate), Some(read)) => {
                    match port.needs_work(&project.slug, candidate) {
                        Ok(needs_work) => Some(ci::ReviewGate {
                            gate_hold,
                            automatic_review: true,
                            needs_work,
                            status: read.review_status.clone(),
                        }),
                        Err(error) => {
                            tracing::warn!(event = "review_verdict_unreadable", project = %project.slug, error = %error);
                            return;
                        }
                    }
                }
                _ => gate_hold.map(|hold| ci::ReviewGate {
                    gate_hold: Some(hold),
                    automatic_review: false,
                    needs_work: false,
                    status: None,
                }),
            };
            let head_state = head
                .as_ref()
                .and_then(|_| states.next())
                .map(|read| read.state);
            for event in ci::events(
                &project.slug,
                candidate.as_ref(),
                candidate_state,
                gate.as_ref(),
                head.as_ref(),
                head_state,
            ) {
                append(&event);
            }
            for ((branch, head), observed) in dependencies.into_iter().zip(states) {
                for check in observed.failed_checks {
                    append(&Event::DependencyFailing {
                        project: project.slug.clone(),
                        branch: branch.clone(),
                        head: head.clone(),
                        check_run_id: check.id,
                        check_name: check.name,
                        conclusion: check.conclusion,
                    });
                }
            }
        }
        Ok(CiRead::Deferred(until)) => {
            tracing::debug!(event = "ci_poll_deferred", project = %project.slug, until = %until);
        }
        Err(err) => tracing::warn!(event = "ci_unreadable", project = %project.slug, error = %err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::interfaces::ReviewReadiness;

    #[test]
    fn a_project_not_admitted_here_has_its_ci_read_as_one_that_did_not_opt_in() {
        assert!(!gates_ci(&ReviewReadiness::Unmet(
            "the reviewer App lacks statuses: write".into()
        )));
    }

    #[test]
    fn while_github_cannot_be_asked_the_candidate_still_waits_for_its_review() {
        assert!(gates_ci(&ReviewReadiness::CannotAsk("unreachable".into())));
    }
}
