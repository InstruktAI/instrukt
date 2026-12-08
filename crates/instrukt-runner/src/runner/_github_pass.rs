//! The project's GitHub pass: CI observation for canonical, candidate and
//! dependency heads, automatic review readiness, and review orchestration.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::github;
use instrukt_core::ids::CommitSha;
use jiff::Timestamp;

use super::{Considered, ProjectOwedSources, RunnerContext};
use crate::ci::{self, CiClient, CiRead};
use crate::consumers::ProjectNotices;
use crate::event_log::DbEventLog;
use crate::events::Event;
use crate::sources;
use crate::state::{
    ReadSubjectKind, RunnerState, load_read_heads, prune_read_heads, read_heads_need_prune,
    record_read_heads,
};

const CANDIDATE_SUBJECT_KEY: &str = "integrate";
const CANONICAL_SUBJECT_KEY: &str = "main";

pub(super) struct CandidateObservation<'a> {
    pub(super) observed: &'a sources::MainObservation,
    pub(super) gate_hold: Option<crate::events::GateHoldCause>,
}

/// What triggered this project's GitHub pass: safety sweep, coalesced
/// change notices since the previous round, and transient in-process owed
/// reads carried from an unfinished earlier round.
pub(crate) struct RoundTrigger<'a> {
    pub(crate) sweep: bool,
    pub(crate) notices: &'a ProjectNotices,
    pub(crate) owed: &'a mut ProjectOwedSources,
}

/// The project's GitHub pass: canonical, candidate and dependency heads read
/// in one conditional pass when triggered, and what they found appended.
pub(super) fn github_pass(
    cx: &RunnerContext<'_>,
    state: &RunnerState,
    log: &DbEventLog,
    considered: &Considered,
    candidate_obs: CandidateObservation<'_>,
    trigger: &mut RoundTrigger<'_>,
    clock: &dyn Fn() -> Timestamp,
) {
    let now = log.now();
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
    // Project-level readiness/credential gate (`event-activation`, `github-apps`):
    // before asking `port.readiness` (which issues installation credentials),
    // check locally whether this project owes ANY GitHub read or write in CI
    // observation, review observation, proposals, or verdict publication.
    // When nothing is owed on an idle round between sweeps, skip `port.readiness`
    // and `credentials.credential` completely while still running every-round
    // local acting from cached pages, cached CI, and local `review_publications`.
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
            Vec::new()
        }
    };
    let ci_owed = has_owed_ci_work(state, &project.slug, observed, &dependencies, trigger);
    let review_owed = considered.review
        && crate::review::has_owed_github_work(
            cx,
            state,
            considered,
            observed.candidate.as_ref(),
            &repository,
            trigger,
        );
    if considered.review && !ci_owed && !review_owed {
        ci_read(
            cx,
            state,
            log,
            considered,
            observed,
            &dependencies,
            true,
            gate_hold,
            trigger,
            &api_url,
            &repository,
            clock,
            now,
        );
        crate::review::pass(
            cx,
            state,
            log,
            considered,
            observed.candidate.as_ref(),
            "",
            &api_url,
            &repository,
            trigger,
            clock,
        );
        return;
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
        &dependencies,
        readiness.as_ref().is_some_and(gates_ci),
        gate_hold,
        trigger,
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
                trigger,
                clock,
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

/// Pure local check (zero GitHub calls): whether any live CI commit
/// (candidate, canonical head, or selected dependency head) owes a GitHub CI
/// read on this round.
fn has_owed_ci_work(
    state: &RunnerState,
    project: &instrukt_core::ids::ProjectSlug,
    observed: &sources::MainObservation,
    dependencies: &[(String, CommitSha)],
    trigger: &RoundTrigger<'_>,
) -> bool {
    let candidate = observed.candidate.as_ref();
    let head = observed.remote_main.as_ref();
    if candidate.is_none() && head.is_none() && dependencies.is_empty() {
        return false;
    }
    if trigger.sweep {
        return true;
    }
    let read_heads = load_read_heads(state, project).unwrap_or_default();
    let mut active_commits = BTreeSet::new();
    if let Some(sha) = candidate {
        active_commits.insert(sha);
        if read_heads.get(&(ReadSubjectKind::Candidate, CANDIDATE_SUBJECT_KEY.to_owned()))
            != Some(sha)
        {
            return true;
        }
    }
    if let Some(sha) = head {
        active_commits.insert(sha);
        if read_heads.get(&(ReadSubjectKind::Canonical, CANONICAL_SUBJECT_KEY.to_owned()))
            != Some(sha)
        {
            return true;
        }
    }
    for (branch, sha) in dependencies {
        active_commits.insert(sha);
        if read_heads.get(&(ReadSubjectKind::Dependency, branch.clone())) != Some(sha) {
            return true;
        }
    }
    trigger
        .notices
        .commits
        .iter()
        .chain(trigger.owed.ci_commits.iter())
        .any(|sha| active_commits.contains(sha))
}

/// The CI read of the GitHub pass: canonical, candidate and selected
/// dependency heads, gated between sweeps by change notices, Git-found new
/// heads (via durable `read_heads`), and transient in-process owed commits.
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
    dependencies: &[(String, CommitSha)],
    review_gate: bool,
    gate_hold: Option<crate::events::GateHoldCause>,
    trigger: &mut RoundTrigger<'_>,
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
    let read_heads = match load_read_heads(state, &project.slug) {
        Ok(heads) => heads,
        Err(error) => {
            tracing::warn!(event = "read_heads_unreadable", project = %project.slug, error = %error);
            BTreeMap::new()
        }
    };
    // Prune durable `read_heads` only when loaded rows contain a subject key
    // absent from live Git observation (zero writer-lock writes on idle rounds).
    let live_candidate: BTreeSet<String> = candidate
        .as_ref()
        .map(|_| CANDIDATE_SUBJECT_KEY.to_owned())
        .into_iter()
        .collect();
    let live_canonical: BTreeSet<String> = head
        .as_ref()
        .map(|_| CANONICAL_SUBJECT_KEY.to_owned())
        .into_iter()
        .collect();
    let live_deps: BTreeSet<String> = dependencies
        .iter()
        .map(|(branch, _)| branch.clone())
        .collect();
    for (kind, live) in [
        (ReadSubjectKind::Candidate, &live_candidate),
        (ReadSubjectKind::Canonical, &live_canonical),
        (ReadSubjectKind::Dependency, &live_deps),
    ] {
        if read_heads_need_prune(&read_heads, kind, live)
            && let Err(error) = prune_read_heads(state, &project.slug, kind, live)
        {
            tracing::warn!(event = "read_heads_prune_failed", project = %project.slug, kind = kind.as_str(), error = %error);
        }
    }
    if candidate.is_none() && head.is_none() && dependencies.is_empty() {
        trigger.owed.ci_commits.clear();
        return;
    }

    let mut active_commits = BTreeSet::new();
    let mut git_found_new = BTreeSet::new();
    if let Some(sha) = &candidate {
        active_commits.insert(sha.clone());
        if read_heads.get(&(ReadSubjectKind::Candidate, CANDIDATE_SUBJECT_KEY.to_owned()))
            != Some(sha)
        {
            git_found_new.insert(sha.clone());
        }
    }
    if let Some(sha) = &head {
        active_commits.insert(sha.clone());
        if read_heads.get(&(ReadSubjectKind::Canonical, CANONICAL_SUBJECT_KEY.to_owned()))
            != Some(sha)
        {
            git_found_new.insert(sha.clone());
        }
    }
    for (branch, sha) in dependencies {
        active_commits.insert(sha.clone());
        if read_heads.get(&(ReadSubjectKind::Dependency, branch.clone())) != Some(sha) {
            git_found_new.insert(sha.clone());
        }
    }
    trigger
        .owed
        .ci_commits
        .retain(|sha| active_commits.contains(sha));

    let mut wanted: BTreeSet<CommitSha> = if trigger.sweep {
        active_commits.clone()
    } else {
        trigger
            .notices
            .commits
            .iter()
            .chain(git_found_new.iter())
            .chain(trigger.owed.ci_commits.iter())
            .filter(|sha| active_commits.contains(*sha))
            .cloned()
            .collect()
    };

    // On a project admitted for automatic review, the reviewer bot's review
    // status is no CI result: classification must tell it apart, or the
    // read waits. `identities()` reads local configuration only (no GitHub
    // call), so resolving it before the `wanted.is_empty()` fast path also
    // enables local candidate-gate re-evaluation against cached CI state.
    let (review, reviewer_bot) = if review_gate {
        let Some(port) = &cx.wiring.review else {
            tracing::warn!(event = "review_unavailable", project = %project.slug, cause = "work's automatic review capability unavailable");
            return;
        };
        match port.identities() {
            Ok(identities) => (Some(port), Some(identities.reviewer)),
            Err(error) => {
                tracing::warn!(event = "review_identities_unreadable", project = %project.slug, error = %error);
                return;
            }
        }
    } else {
        (None, None)
    };

    if wanted.is_empty() {
        // Even with zero GitHub CI reads owed, a local gate change (revised
        // change request, owner-gate release, or local needs-work verdict) can
        // change the candidate's completed result against its cached CI state.
        if let Some(cand) = candidate.as_ref()
            && let Ok(Some(cached_cand)) = ci::cached_commit_checks(
                state,
                &project.slug,
                api_url,
                repository,
                cand,
                reviewer_bot.as_ref(),
            )
        {
            let cached_head = head.as_ref().and_then(|main_head| {
                ci::cached_commit_checks(
                    state,
                    &project.slug,
                    api_url,
                    repository,
                    main_head,
                    reviewer_bot.as_ref(),
                )
                .ok()
                .flatten()
                .map(|c| c.state)
            });
            let gate = match review {
                Some(port) => match port.needs_work(&project.slug, cand) {
                    Ok(needs_work) => Some(ci::ReviewGate {
                        gate_hold,
                        automatic_review: true,
                        needs_work,
                        status: cached_cand.review_status.clone(),
                    }),
                    Err(error) => {
                        tracing::warn!(event = "review_verdict_unreadable", project = %project.slug, error = %error);
                        return;
                    }
                },
                None => gate_hold.map(|hold| ci::ReviewGate {
                    gate_hold: Some(hold),
                    automatic_review: false,
                    needs_work: false,
                    status: None,
                }),
            };
            for event in ci::events(
                &project.slug,
                Some(cand),
                Some(cached_cand.state),
                gate.as_ref(),
                None,
                cached_head,
            ) {
                if !matches!(log.is_logged(&event), Ok(true)) {
                    append(&event);
                }
            }
        }
        return;
    }

    // When the candidate is read between sweeps for `no_ci` classification and
    // the canonical head is not already in `wanted`, reuse canonical head's
    // cached validator state if available, else read canonical head once.
    let mut cached_head_state = None;
    if let (Some(cand), Some(main_head)) = (candidate.as_ref(), head.as_ref())
        && wanted.contains(cand)
        && !wanted.contains(main_head)
    {
        match ci::cached_commit_checks(
            state,
            &project.slug,
            api_url,
            repository,
            main_head,
            reviewer_bot.as_ref(),
        ) {
            Ok(Some(cached)) => cached_head_state = Some(cached.state),
            Ok(None) | Err(_) => {
                wanted.insert(main_head.clone());
            }
        }
    }

    let Some(credentials) = &cx.wiring.github_credentials else {
        tracing::warn!(event="ci_app_unavailable",project=%project.slug,cause="work credential capability unavailable");
        trigger.owed.ci_commits.extend(wanted);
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
            trigger.owed.ci_commits.extend(wanted);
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
    if let Some(reviewer) = reviewer_bot.clone() {
        client = client.with_reviewer(reviewer);
    }

    let ordered_commits: Vec<CommitSha> = wanted.iter().cloned().collect();
    let commit_refs: Vec<&CommitSha> = ordered_commits.iter().collect();
    match client.read(&commit_refs, now) {
        Ok(CiRead::States(states)) => {
            let results: BTreeMap<CommitSha, ci::CommitChecks> =
                ordered_commits.into_iter().zip(states).collect();

            // Persist durable `read_heads` strictly off the network after the
            // read completed, skipping rows whose recorded head already matches.
            let mut to_record: Vec<(ReadSubjectKind, &str, &CommitSha)> = Vec::new();
            if let Some(sha) = candidate.as_ref()
                && results.contains_key(sha)
                && read_heads.get(&(ReadSubjectKind::Candidate, CANDIDATE_SUBJECT_KEY.to_owned()))
                    != Some(sha)
            {
                to_record.push((ReadSubjectKind::Candidate, CANDIDATE_SUBJECT_KEY, sha));
            }
            if let Some(sha) = head.as_ref()
                && results.contains_key(sha)
                && read_heads.get(&(ReadSubjectKind::Canonical, CANONICAL_SUBJECT_KEY.to_owned()))
                    != Some(sha)
            {
                to_record.push((ReadSubjectKind::Canonical, CANONICAL_SUBJECT_KEY, sha));
            }
            for (branch, sha) in dependencies {
                if results.contains_key(sha)
                    && read_heads.get(&(ReadSubjectKind::Dependency, branch.clone())) != Some(sha)
                {
                    to_record.push((ReadSubjectKind::Dependency, branch.as_str(), sha));
                }
            }
            if let Err(error) = record_read_heads(state, &project.slug, &to_record, now) {
                tracing::warn!(event = "read_heads_record_failed", project = %project.slug, error = %error);
            }
            for sha in results.keys() {
                trigger.owed.ci_commits.remove(sha);
            }

            let fallback_candidate = if let Some(cand) = candidate.as_ref()
                && !results.contains_key(cand)
            {
                ci::cached_commit_checks(
                    state,
                    &project.slug,
                    api_url,
                    repository,
                    cand,
                    reviewer_bot.as_ref(),
                )
                .ok()
                .flatten()
            } else {
                None
            };
            let candidate_read = candidate
                .as_ref()
                .and_then(|sha| results.get(sha))
                .or(fallback_candidate.as_ref());
            let candidate_state = candidate_read.map(|read| read.state);
            let gate = match (review, candidate.as_ref(), candidate_read) {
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
            let head_read = head.as_ref().and_then(|sha| results.get(sha));
            let head_state = head_read.map(|read| read.state).or(cached_head_state);
            let head_for_event = head_read.and(head.as_ref());
            for event in ci::events(
                &project.slug,
                candidate.as_ref(),
                candidate_state,
                gate.as_ref(),
                head_for_event,
                head_state,
            ) {
                if !matches!(log.is_logged(&event), Ok(true)) {
                    append(&event);
                }
            }
            for (branch, dep_sha) in dependencies {
                if let Some(observed) = results.get(dep_sha) {
                    for check in &observed.failed_checks {
                        append(&Event::DependencyFailing {
                            project: project.slug.clone(),
                            branch: branch.clone(),
                            head: dep_sha.clone(),
                            check_run_id: check.id,
                            check_name: check.name.clone(),
                            conclusion: check.conclusion.clone(),
                        });
                    }
                }
            }
        }
        Ok(CiRead::Deferred(until)) => {
            trigger.owed.ci_commits.extend(wanted);
            tracing::debug!(event = "ci_poll_deferred", project = %project.slug, until = %until);
        }
        Err(err) => {
            match err {
                ci::CiError::Status { status, .. } => {
                    credentials.observe_http_status(
                        repository,
                        github::Operation::Observe,
                        status,
                        false,
                    );
                }
                ci::CiError::RateLimited { status, .. } => {
                    credentials.observe_http_status(
                        repository,
                        github::Operation::Observe,
                        status,
                        true,
                    );
                }
                _ => {}
            }
            trigger.owed.ci_commits.extend(wanted);
            tracing::warn!(event = "ci_unreadable", project = %project.slug, error = %err);
        }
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
