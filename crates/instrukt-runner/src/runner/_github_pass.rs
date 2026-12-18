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

/// Empty `subject_key` for single-subject candidate and canonical rows in
/// `read_heads` (`state-database`, `read_heads`).
const CANDIDATE_SUBJECT_KEY: &str = "";
const CANONICAL_SUBJECT_KEY: &str = "";

pub(super) struct CandidateObservation<'a> {
    pub(super) observed: &'a sources::MainObservation,
    pub(super) gate_hold: Option<crate::events::GateHoldCause>,
    pub(super) contributions_raw_route_ready: bool,
}

/// What triggered this project's GitHub pass: safety sweep, coalesced
/// change notices since the previous round, and transient in-process owed
/// reads carried from an unfinished earlier round.
pub(crate) struct RoundTrigger<'a> {
    pub(crate) sweep: bool,
    pub(crate) notices: &'a ProjectNotices,
    pub(crate) owed: &'a mut ProjectOwedSources,
}

/// Single-owner CI read plan built once before `port.readiness` and consumed
/// by both the pre-readiness gate and [`ci_read`].
struct CiPlan {
    read_heads: BTreeMap<(ReadSubjectKind, String), CommitSha>,
    dependencies: Option<Vec<(String, CommitSha)>>,
    wanted: BTreeSet<CommitSha>,
}

fn plan_ci_reads(
    state: &RunnerState,
    project: &instrukt_core::ids::ProjectSlug,
    observed: &sources::MainObservation,
    dependencies: Option<Vec<(String, CommitSha)>>,
    trigger: &mut RoundTrigger<'_>,
) -> CiPlan {
    let read_heads = match load_read_heads(state, project) {
        Ok(heads) => heads,
        Err(error) => {
            tracing::warn!(event = "read_heads_unreadable", project = %project, error = %error);
            BTreeMap::new()
        }
    };
    let candidate = observed.candidate.as_ref();
    let head = observed.remote_main.as_ref();
    let mut active_commits = BTreeSet::new();
    let mut git_found_new = BTreeSet::new();
    if let Some(sha) = candidate {
        active_commits.insert(sha.clone());
        if read_heads.get(&(ReadSubjectKind::Candidate, CANDIDATE_SUBJECT_KEY.to_owned()))
            != Some(sha)
        {
            git_found_new.insert(sha.clone());
        }
    }
    if let Some(sha) = head {
        active_commits.insert(sha.clone());
        if read_heads.get(&(ReadSubjectKind::Canonical, CANONICAL_SUBJECT_KEY.to_owned()))
            != Some(sha)
        {
            git_found_new.insert(sha.clone());
        }
    }
    if let Some(deps) = &dependencies {
        for (branch, sha) in deps {
            active_commits.insert(sha.clone());
            if read_heads.get(&(ReadSubjectKind::Dependency, branch.clone())) != Some(sha) {
                git_found_new.insert(sha.clone());
            }
        }
        // Only drop stale owed commits when dependency discovery succeeded; a
        // failed dependency read must leave owed dependency commits intact.
        trigger
            .owed
            .ci_commits
            .retain(|sha| active_commits.contains(sha));
    }

    let wanted: BTreeSet<CommitSha> = if trigger.sweep {
        active_commits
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
    CiPlan {
        read_heads,
        dependencies,
        wanted,
    }
}

/// The project's GitHub pass: canonical, candidate and dependency heads read
/// in one conditional pass when triggered, and what they found appended.
/// Returns `true` when every scheduled GitHub read completed without error or
/// deferral.
pub(super) fn github_pass(
    cx: &RunnerContext<'_>,
    state: &RunnerState,
    log: &DbEventLog,
    considered: &Considered,
    candidate_obs: CandidateObservation<'_>,
    trigger: &mut RoundTrigger<'_>,
    clock: &dyn Fn() -> Timestamp,
) -> bool {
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
            trigger.owed.retain_notices(trigger.notices, trigger.sweep);
            tracing::warn!(event = "github_api_url_unreadable", error = %err);
            return false;
        }
    };
    let repository = match github::code_host(&considered.config, &api_url, &project.root) {
        Ok(github::CodeHost::GitHub { repository }) => repository,
        Ok(github::CodeHost::Elsewhere { .. }) => {
            return true;
        }
        Err(err) => {
            trigger.owed.retain_notices(trigger.notices, trigger.sweep);
            tracing::debug!(event = "ci_repository_unresolved", project = %project.slug, error = %err);
            return false;
        }
    };
    match ci::credential_deferral(state, &project.slug, now) {
        Ok(Some(until)) => {
            trigger.owed.retain_notices(trigger.notices, trigger.sweep);
            tracing::debug!(event="ci_app_deferred",project=%project.slug,until=%until);
            return false;
        }
        Ok(None) => {}
        Err(error) => {
            trigger.owed.retain_notices(trigger.notices, trigger.sweep);
            tracing::warn!(event="ci_observation_state_failed",error=%error);
            return false;
        }
    }
    // Canonical/candidate CI still progresses when dependency discovery fails;
    // keep `None` distinct from an empty list so a read failure never prunes
    // dependency `read_heads` or drops owed dependency commits.
    let dependencies = match considered
        .config
        .dependency_branch_prefixes()
        .map_err(|error| error.to_string())
        .and_then(|prefixes| {
            sources::dependency_heads(&project.root, &prefixes).map_err(|error| error.to_string())
        }) {
        Ok(heads) => Some(heads),
        Err(error) => {
            tracing::warn!(event="dependency_heads_unreadable", project=%project.slug, error=%error);
            None
        }
    };

    // Single-owner local planners built once before `port.readiness` and
    // consumed directly by `ci_read`, `review::pass`, and `contributions::pass`.
    let ci_plan = considered
        .events
        .then(|| plan_ci_reads(state, &project.slug, observed, dependencies, trigger));
    let prepared_review = if considered.review {
        Some(crate::review::prepare(
            cx,
            state,
            considered,
            observed.candidate.as_ref(),
            &repository,
            trigger,
        ))
    } else {
        None
    };
    let mut prepared_contributions = crate::contributions::prepare(
        cx,
        state,
        considered,
        observed.candidate.as_ref(),
        &repository,
        candidate_obs.contributions_raw_route_ready,
        trigger,
    );
    let ci_owed = ci_plan.as_ref().is_some_and(|plan| !plan.wanted.is_empty());
    let review_owed = prepared_review
        .as_ref()
        .is_some_and(|prepared| prepared.github_owed);
    let contributions_owed = prepared_contributions.active && prepared_contributions.github_owed;

    if !ci_owed && !review_owed && !contributions_owed {
        let unmet = trigger.owed.review_readiness_unmet;
        let ci_ok = match ci_plan {
            Some(plan) => ci_read(
                cx,
                state,
                log,
                considered,
                observed,
                plan,
                considered.review && !unmet,
                gate_hold,
                trigger,
                &api_url,
                &repository,
                clock,
                now,
            ),
            None => true,
        };
        let review_ok = if unmet {
            true
        } else if let Some(prepared) = prepared_review {
            crate::review::pass(
                cx,
                state,
                log,
                considered,
                observed.candidate.as_ref(),
                crate::review::PassObservation::default(),
                &repository,
                prepared,
                trigger,
                clock,
            )
        } else {
            true
        };
        return ci_ok && review_ok;
    }

    // An opted-in project's admission is asked once, before CI is read: a
    // project not admitted here has its CI read as one that did not opt in
    // (`layered-configuration`, Automatic review enablement).
    let readiness = match (
        considered.review && (ci_owed || review_owed),
        &cx.wiring.review,
    ) {
        // Readiness issues credentials, so it reads the clock as CI
        // issuance does: discovery above may have spent seconds.
        (true, Some(port)) => Some(port.readiness(&repository, clock())),
        (true, None) => {
            tracing::warn!(event = "review_unavailable", project = %project.slug, cause = "work's automatic review capability unavailable");
            None
        }
        (false, _) => None,
    };
    let ci_ok = match ci_plan {
        Some(plan) => ci_read(
            cx,
            state,
            log,
            considered,
            observed,
            plan,
            readiness.as_ref().is_some_and(gates_ci)
                || (considered.review
                    && !(ci_owed || review_owed)
                    && !trigger.owed.review_readiness_unmet),
            gate_hold,
            trigger,
            &api_url,
            &repository,
            clock,
            now,
        ),
        None => true,
    };
    let maintenance_cx = crate::maintenance::EvalContext::new(
        cx.home,
        state,
        &considered.config,
        now,
        crate::maintenance::AnnouncePolicy::DeferToWake,
    );
    if considered.review && (ci_owed || review_owed) {
        crate::maintenance::observe_review_readiness(
            &maintenance_cx,
            &project.slug,
            readiness.as_ref(),
        );
    }

    // Check outside-contribution readiness under the project App once when
    // contribution work is owed on this serving computer.
    let (contributions_read_token, contributions_read_ok) = if contributions_owed {
        if let Some(port) = &cx.wiring.contributions {
            match port.read_token(&repository, clock()) {
                Ok(token) => {
                    trigger.owed.contributions_readiness_unmet = false;
                    (Some(token), true)
                }
                Err(crate::interfaces::ContributionPortError::Unready(finding)) => {
                    trigger.owed.contributions_readiness_unmet = true;
                    tracing::warn!(
                        event = "contributions_readiness_unmet",
                        project = %project.slug,
                        finding = %finding
                    );
                    (None, true)
                }
                Err(error) => {
                    trigger
                        .owed
                        .retain_contribution_notices(trigger.notices, trigger.sweep);
                    tracing::warn!(
                        event = "contributions_readiness_unavailable",
                        project = %project.slug,
                        error = %error
                    );
                    (None, false)
                }
            }
        } else {
            (None, true)
        }
    } else {
        (None, true)
    };

    // Open company-home proposals before the shared pull-request listing when
    // automatic review is admitted and ready.
    let mut review_ready_token: Option<std::sync::Arc<instrukt_core::github::Credential>> = None;
    let mut review_ok = true;
    let mut review_prepared_for_pass = None;
    let mut opened_proposals = crate::review::OpenedProposals::default();
    match readiness {
        Some(instrukt_core::interfaces::ReviewReadiness::Met { observation }) => {
            trigger.owed.review_readiness_unmet = false;
            if let Some(mut prepared) = prepared_review {
                let pass_inputs = crate::review::PassInputs {
                    cx,
                    state,
                    log,
                    considered,
                    candidate: observed.candidate.as_ref(),
                    repository: &repository,
                    clock,
                };
                match crate::review::open_proposals(&pass_inputs, &mut prepared, trigger) {
                    Ok(opened) => {
                        opened_proposals = opened;
                        review_ready_token = Some(observation);
                        review_prepared_for_pass = Some(prepared);
                    }
                    Err(error) => {
                        trigger
                            .owed
                            .retain_review_notices(trigger.notices, trigger.sweep);
                        tracing::warn!(event = "review_observation_failed", project = %project.slug, error = %error);
                        review_ok = false;
                    }
                }
            }
        }
        Some(instrukt_core::interfaces::ReviewReadiness::Unmet(finding)) => {
            trigger.owed.review_readiness_unmet = true;
            tracing::warn!(event = "review_readiness_unmet", project = %project.slug, finding = %finding);
        }
        Some(instrukt_core::interfaces::ReviewReadiness::CannotAsk(cause)) => {
            // Recorded after the CI read, which would otherwise clear it.
            if let Err(error) = ci::record_source_cause(state, &project.slug, &cause, clock()) {
                tracing::warn!(event = "ci_observation_state_failed", error = %error);
            }
            trigger
                .owed
                .retain_review_notices(trigger.notices, trigger.sweep);
            tracing::warn!(event = "review_readiness_unavailable", project = %project.slug, cause = %cause);
            review_ok = false;
        }
        None => {
            if considered.review && (ci_owed || review_owed) {
                trigger
                    .owed
                    .retain_review_notices(trigger.notices, trigger.sweep);
                review_ok = false;
            } else if !trigger.owed.review_readiness_unmet {
                review_prepared_for_pass = prepared_review;
            }
        }
    }

    let contributions_ready = contributions_owed && contributions_read_token.is_some();
    let review_needs_pulls = review_ready_token.is_some()
        && review_prepared_for_pass.as_ref().is_some_and(|prepared| {
            crate::review::needs_live_listing(trigger, opened_proposals.pulls_changed)
                || !prepared.has_classified()
        });
    let shared_listing_needed = review_needs_pulls || contributions_ready;

    // One shared conditional pull-request listing serves automatic review,
    // outside contribution intake, or both without duplicate page reads.
    let mut shared_pulls = if shared_listing_needed {
        let listing_token = review_ready_token
            .as_deref()
            .map(instrukt_core::github::Credential::token)
            .or_else(|| {
                contributions_read_token
                    .as_deref()
                    .map(instrukt_core::github::Credential::token)
            });
        if let Some(token) = listing_token {
            let obs_request = crate::review::ObservationRequest {
                state,
                project: &project.slug,
                api_url: &api_url,
                repository: &repository,
                token,
                now,
                meter: cx.meter,
                credentials: cx.wiring.github_credentials.as_deref(),
            };
            let cached = review_prepared_for_pass
                .as_mut()
                .and_then(crate::review::PreparedReview::take_cached_observation)
                .or_else(|| prepared_contributions.take_cached_observation());
            let force_live = opened_proposals.pulls_changed
                || (contributions_ready && trigger.owed.contributions_listing);
            match crate::review::observe_pulls(&obs_request, cached, force_live, trigger) {
                Ok(pulls) => {
                    trigger.owed.contributions_listing = false;
                    Some(pulls)
                }
                Err(error) => {
                    if review_prepared_for_pass.is_some() {
                        trigger
                            .owed
                            .retain_review_notices(trigger.notices, trigger.sweep);
                        tracing::warn!(event = "review_observation_failed", project = %project.slug, error = %error);
                        review_ok = false;
                    }
                    if contributions_ready {
                        trigger
                            .owed
                            .retain_contribution_notices(trigger.notices, trigger.sweep);
                        tracing::warn!(event = "contributions_observation_failed", project = %project.slug, error = %error);
                    }
                    None
                }
            }
        } else {
            None
        }
    } else {
        None
    };

    if let Some(prepared) = review_prepared_for_pass
        && (shared_pulls.is_some() || !review_needs_pulls)
    {
        let review_pulls = if review_ready_token.is_none() {
            None
        } else if contributions_ready {
            shared_pulls.clone()
        } else {
            shared_pulls.take()
        };
        review_ok = crate::review::pass(
            cx,
            state,
            log,
            considered,
            observed.candidate.as_ref(),
            crate::review::PassObservation {
                pulls: review_pulls,
                opened: opened_proposals,
            },
            &repository,
            prepared,
            trigger,
            clock,
        );
    }

    let contributions_ok = if contributions_ready {
        match (shared_pulls.as_ref(), cx.wiring.contributions.as_deref()) {
            (Some(pulls), Some(port)) => {
                let pass_inputs = crate::contributions::ContributionPassInputs {
                    state,
                    considered,
                    candidate: observed.candidate.as_ref(),
                    repository: &repository,
                    pulls,
                    port,
                    screening: cx.wiring.contribution_screening.as_deref(),
                    meter: cx.meter,
                    read_token: contributions_read_token
                        .as_deref()
                        .map(instrukt_core::github::Credential::token),
                    now,
                    clock,
                };
                let pass_result =
                    crate::contributions::pass(&pass_inputs, prepared_contributions, trigger);
                pass_result.completed
            }
            (None, _) => false,
            (_, None) => true,
        }
    } else {
        contributions_read_ok
    };

    ci_ok && review_ok && contributions_ok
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

fn load_cached_checks(
    state: &RunnerState,
    project: &instrukt_core::ids::ProjectSlug,
    api_url: &str,
    repository: &str,
    commit: &CommitSha,
    reviewer: Option<&instrukt_core::github::Bot>,
    contribution_bar: Option<ci::ContributionBarIdentity>,
) -> Option<ci::CommitChecks> {
    match ci::cached_commit_checks_with_bar(
        state,
        project,
        api_url,
        repository,
        commit,
        reviewer,
        contribution_bar,
    ) {
        Ok(cached) => cached,
        Err(error) => {
            tracing::warn!(
                event = "ci_cached_checks_unreadable",
                project = %project,
                commit = %commit,
                error = %error
            );
            None
        }
    }
}

fn load_cached_candidate_checks(
    state: &RunnerState,
    project: &instrukt_core::ids::ProjectSlug,
    api_url: &str,
    repository: &str,
    commit: &CommitSha,
    canonical_branch: &str,
    filter: ci::CachedCheckFilter<'_>,
) -> Option<ci::CandidateChecks> {
    match ci::cached_candidate_checks_filtered(
        state,
        project,
        api_url,
        repository,
        commit,
        canonical_branch,
        filter,
    ) {
        Ok(cached) => cached,
        Err(error) => {
            tracing::warn!(
                event = "ci_cached_checks_unreadable",
                project = %project,
                commit = %commit,
                error = %error
            );
            None
        }
    }
}

fn report_ci_error(
    credentials: &dyn crate::interfaces::GitHubCredentials,
    repository: &str,
    project: &instrukt_core::ids::ProjectSlug,
    err: &ci::CiError,
) {
    match err {
        ci::CiError::Status { status, .. } => {
            credentials.observe_http_status(repository, github::Operation::Observe, *status, false);
        }
        ci::CiError::RateLimited { status, .. } => {
            credentials.observe_http_status(repository, github::Operation::Observe, *status, true);
        }
        _ => {}
    }
    tracing::warn!(event = "ci_unreadable", project = %project, error = %err);
}

/// The CI read of the GitHub pass: canonical, candidate and selected
/// dependency heads, consuming the pre-built [`CiPlan`]. Returns `true` when
/// all planned reads completed without deferral or error.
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
    plan: CiPlan,
    review_gate: bool,
    gate_hold: Option<crate::events::GateHoldCause>,
    trigger: &mut RoundTrigger<'_>,
    api_url: &str,
    repository: &str,
    clock: &dyn Fn() -> Timestamp,
    now: Timestamp,
) -> bool {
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
    let CiPlan {
        read_heads,
        dependencies,
        mut wanted,
    } = plan;
    // Prune durable `read_heads` only when loaded rows contain a subject key
    // absent from live Git observation (zero writer-lock writes on idle rounds).
    // When dependency discovery failed (`dependencies.is_none()`), skip
    // `Dependency` pruning so failed discovery never erases known heads.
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
    for (kind, live) in [
        (ReadSubjectKind::Candidate, &live_candidate),
        (ReadSubjectKind::Canonical, &live_canonical),
    ] {
        if read_heads_need_prune(&read_heads, kind, live)
            && let Err(error) = prune_read_heads(state, &project.slug, kind, live)
        {
            tracing::warn!(event = "read_heads_prune_failed", project = %project.slug, kind = kind.as_str(), error = %error);
        }
    }
    if let Some(deps) = &dependencies {
        let live_deps: BTreeSet<String> = deps.iter().map(|(branch, _)| branch.clone()).collect();
        if read_heads_need_prune(&read_heads, ReadSubjectKind::Dependency, &live_deps)
            && let Err(error) = prune_read_heads(
                state,
                &project.slug,
                ReadSubjectKind::Dependency,
                &live_deps,
            )
        {
            tracing::warn!(event = "read_heads_prune_failed", project = %project.slug, kind = ReadSubjectKind::Dependency.as_str(), error = %error);
        }
    }
    if candidate.is_none() && head.is_none() && dependencies.as_ref().is_some_and(Vec::is_empty) {
        trigger.owed.ci_commits.clear();
        return true;
    }

    // On a project admitted for automatic review, the reviewer bot's review
    // status is no CI result: classification must tell it apart, or the
    // read waits. `identities()` reads local configuration only (no GitHub
    // call), so resolving it before the `wanted.is_empty()` fast path also
    // enables local candidate-gate re-evaluation against cached CI state.
    let (review, reviewer) = if review_gate {
        let Some(port) = &cx.wiring.review else {
            trigger.owed.ci_commits.extend(wanted);
            tracing::warn!(event = "review_unavailable", project = %project.slug, cause = "work's automatic review capability unavailable");
            return false;
        };
        match port.identities() {
            Ok(identities) => (
                Some(port),
                Some(ci::ReviewerIdentity {
                    bot: identities.reviewer,
                    app_id: identities.reviewer_app_id,
                }),
            ),
            Err(error) => {
                trigger.owed.ci_commits.extend(wanted);
                tracing::warn!(event = "review_identities_unreadable", project = %project.slug, error = %error);
                return false;
            }
        }
    } else {
        (None, None)
    };
    let reviewer_bot = reviewer.as_ref().map(|r| &r.bot);
    // On a project opted in to outside contributions, resolve the verified
    // project App ID locally so CI separates ONLY that App's
    // `instrukt/contribution-bar` check run across candidate, canonical, and
    // dependency heads (`integration-gate`, "Candidate and verification").
    let contribution_bar = if considered.contributions.is_admitted() {
        let Some(port) = &cx.wiring.contributions else {
            trigger.owed.ci_commits.extend(wanted);
            tracing::warn!(
                event = "contributions_unavailable",
                project = %project.slug,
                cause = "work's outside-contribution capability unavailable"
            );
            return false;
        };
        match port.project_identity() {
            Ok(identity) => Some(ci::ContributionBarIdentity {
                app_id: identity.project_app_id,
            }),
            Err(error) => {
                trigger.owed.ci_commits.extend(wanted);
                tracing::warn!(
                    event = "contributions_identity_unreadable",
                    project = %project.slug,
                    error = %error
                );
                return false;
            }
        }
    } else {
        None
    };
    let check_filter = ci::CachedCheckFilter {
        reviewer: reviewer.as_ref(),
        contribution_bar,
    };

    if wanted.is_empty() {
        // Even with zero GitHub CI reads owed, a local gate change (revised
        // change request, owner-gate release, or local needs-work verdict) can
        // change the candidate's completed result against its cached CI state.
        if let Some(cand) = candidate.as_ref()
            && let Some(cached_cand) = load_cached_candidate_checks(
                state,
                &project.slug,
                api_url,
                repository,
                cand,
                &observed.canonical_branch,
                check_filter,
            )
        {
            let cached_head = head.as_ref().and_then(|main_head| {
                load_cached_checks(
                    state,
                    &project.slug,
                    api_url,
                    repository,
                    main_head,
                    reviewer_bot,
                    contribution_bar,
                )
                .map(|c| c.state)
            });
            let gate = match review {
                Some(port) => match port.needs_work(&project.slug, cand) {
                    Ok(needs_work) => Some(ci::ReviewGate {
                        gate_hold,
                        automatic_review: true,
                        needs_work,
                        status: cached_cand.checks.review_status.clone(),
                        contribution_bar_required: contribution_bar.is_some(),
                        contribution_bar_state: cached_cand.checks.bar_state,
                    }),
                    Err(error) => {
                        tracing::warn!(event = "review_verdict_unreadable", project = %project.slug, error = %error);
                        return false;
                    }
                },
                None => {
                    (gate_hold.is_some() || contribution_bar.is_some()).then_some(ci::ReviewGate {
                        gate_hold,
                        automatic_review: false,
                        needs_work: false,
                        status: None,
                        contribution_bar_required: contribution_bar.is_some(),
                        contribution_bar_state: cached_cand.checks.bar_state,
                    })
                }
            };
            for event in ci::events(
                &project.slug,
                Some(ci::CandidateDecision {
                    sha: cand,
                    state: cached_cand.checks.state,
                    requirements: cached_cand.requirements,
                    review: gate.as_ref(),
                }),
                None,
                cached_head,
            ) {
                if !matches!(log.is_logged(&event), Ok(true)) {
                    append(&event);
                }
            }
        }
        return true;
    }

    // When the candidate is read between sweeps for `no_ci` classification and
    // the canonical head is not already in `wanted`, reuse canonical head's
    // cached validator state if available, else read canonical head once.
    let mut cached_head_state = None;
    if let (Some(cand), Some(main_head)) = (candidate.as_ref(), head.as_ref())
        && wanted.contains(cand)
        && !wanted.contains(main_head)
    {
        match load_cached_checks(
            state,
            &project.slug,
            api_url,
            repository,
            main_head,
            reviewer_bot,
            contribution_bar,
        ) {
            Some(cached) => cached_head_state = Some(cached.state),
            None => {
                wanted.insert(main_head.clone());
            }
        }
    }

    let Some(credentials) = &cx.wiring.github_credentials else {
        tracing::warn!(event="ci_app_unavailable",project=%project.slug,cause="work credential capability unavailable");
        trigger.owed.ci_commits.extend(wanted);
        return false;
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
            return false;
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
    if let Some(reviewer) = reviewer.clone() {
        client = client.with_reviewer(reviewer);
    }
    if let Some(bar) = contribution_bar {
        client = client.with_contribution_bar(bar);
    }
    if let Some(cand) = candidate.as_ref()
        && wanted.contains(cand)
    {
        client = client.with_candidate(cand.clone(), observed.canonical_branch.clone());
    }

    let ordered_commits: Vec<CommitSha> = wanted.iter().cloned().collect();
    let commit_refs: Vec<&CommitSha> = ordered_commits.iter().collect();
    match client.read(&commit_refs, now) {
        Ok(CiRead::States {
            commits: states,
            candidate_requirements,
        }) => {
            let results: BTreeMap<CommitSha, ci::CommitChecks> =
                ordered_commits.into_iter().zip(states).collect();
            let (live_requirements, policy_failed) = match candidate_requirements {
                Some(Ok(req)) => (Some(req), false),
                Some(Err(err)) => {
                    report_ci_error(credentials.as_ref(), repository, &project.slug, &err);
                    (Some(ci::CandidateRequirements::Unavailable), true)
                }
                None => (None, false),
            };

            // Persist durable `read_heads` strictly off the network after the
            // read completed, skipping rows whose recorded head already matches.
            // A candidate whose policy could not be established stays owed and
            // does not advance its `read_heads` row.
            let mut to_record: Vec<(ReadSubjectKind, &str, &CommitSha)> = Vec::new();
            if !policy_failed
                && let Some(sha) = candidate.as_ref()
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
            if let Some(deps) = &dependencies {
                for (branch, sha) in deps {
                    if results.contains_key(sha)
                        && read_heads.get(&(ReadSubjectKind::Dependency, branch.clone()))
                            != Some(sha)
                    {
                        to_record.push((ReadSubjectKind::Dependency, branch.as_str(), sha));
                    }
                }
            }
            if let Err(error) = record_read_heads(state, &project.slug, &to_record, now) {
                tracing::warn!(event = "read_heads_record_failed", project = %project.slug, error = %error);
            }
            for sha in results.keys() {
                if policy_failed && candidate.as_ref() == Some(sha) {
                    continue;
                }
                trigger.owed.ci_commits.remove(sha);
            }
            if policy_failed && let Some(cand) = candidate.as_ref() {
                trigger.owed.ci_commits.insert(cand.clone());
            }

            let fallback_candidate = if let Some(cand) = candidate.as_ref()
                && !results.contains_key(cand)
            {
                load_cached_candidate_checks(
                    state,
                    &project.slug,
                    api_url,
                    repository,
                    cand,
                    &observed.canonical_branch,
                    check_filter,
                )
            } else {
                None
            };
            let candidate_read = candidate
                .as_ref()
                .and_then(|sha| results.get(sha))
                .or_else(|| fallback_candidate.as_ref().map(|c| &c.checks));
            let resolved_requirements = live_requirements
                .or_else(|| fallback_candidate.as_ref().map(|c| c.requirements))
                .unwrap_or(ci::CandidateRequirements::Unavailable);
            let gate = match (review, candidate.as_ref(), candidate_read) {
                (Some(port), Some(candidate), Some(read)) => {
                    match port.needs_work(&project.slug, candidate) {
                        Ok(needs_work) => Some(ci::ReviewGate {
                            gate_hold,
                            automatic_review: true,
                            needs_work,
                            status: read.review_status.clone(),
                            contribution_bar_required: contribution_bar.is_some(),
                            contribution_bar_state: read.bar_state,
                        }),
                        Err(error) => {
                            tracing::warn!(event = "review_verdict_unreadable", project = %project.slug, error = %error);
                            return false;
                        }
                    }
                }
                (_, _, read) => {
                    (gate_hold.is_some() || contribution_bar.is_some()).then_some(ci::ReviewGate {
                        gate_hold,
                        automatic_review: false,
                        needs_work: false,
                        status: None,
                        contribution_bar_required: contribution_bar.is_some(),
                        contribution_bar_state: read.and_then(|r| r.bar_state),
                    })
                }
            };
            let candidate_decision =
                candidate
                    .as_ref()
                    .zip(candidate_read)
                    .map(|(sha, read)| ci::CandidateDecision {
                        sha,
                        state: read.state,
                        requirements: resolved_requirements,
                        review: gate.as_ref(),
                    });
            let head_read = head.as_ref().and_then(|sha| results.get(sha));
            let head_state = head_read.map(|read| read.state).or(cached_head_state);
            let head_for_event = head_read.and(head.as_ref());
            for event in ci::events(
                &project.slug,
                candidate_decision,
                head_for_event,
                head_state,
            ) {
                if !matches!(log.is_logged(&event), Ok(true)) {
                    append(&event);
                }
            }
            if let Some(deps) = &dependencies {
                for (branch, dep_sha) in deps {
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
            !policy_failed
        }
        Ok(CiRead::Deferred(until)) => {
            trigger.owed.ci_commits.extend(wanted);
            tracing::debug!(event = "ci_poll_deferred", project = %project.slug, until = %until);
            false
        }
        Err(err) => {
            report_ci_error(credentials.as_ref(), repository, &project.slug, &err);
            trigger.owed.ci_commits.extend(wanted);
            false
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
