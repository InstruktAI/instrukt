//! The project's GitHub pass: CI observation for canonical, candidate and
//! dependency heads, automatic review readiness, and review orchestration.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::github;
use instrukt_core::ids::CommitSha;
use jiff::Timestamp;

use super::_awaited::{Awaited, ask_awaited};
use super::_dependency_updates::{self, PullsAsked, PullsFetch};
use super::_webhook_recovery;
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
}

/// What triggered this project's GitHub pass: safety sweep, coalesced
/// change notices since the previous round, and transient in-process owed
/// reads carried from an unfinished earlier round.
pub(crate) struct RoundTrigger<'a> {
    /// The round of the long-lived service, which also asks about what a next
    /// step waits for; a bounded tick does not.
    pub(crate) service: bool,
    pub(crate) sweep: bool,
    pub(crate) notices: &'a ProjectNotices,
    pub(crate) owed: &'a mut ProjectOwedSources,
}

/// Single-owner CI read plan built once before `port.readiness` and consumed
/// by both the pre-readiness gate and [`ci_read`].
struct CiPlan {
    read_heads: BTreeMap<(ReadSubjectKind, String), CommitSha>,
    dependencies: Option<Vec<(String, CommitSha)>>,
    git_found_new_deps: Vec<(String, CommitSha)>,
    active_commits: BTreeSet<CommitSha>,
    wanted: BTreeSet<CommitSha>,
    /// Of `wanted`, what is read only because a next step waits for it: never
    /// owed to a later round.
    awaited: BTreeSet<CommitSha>,
}

impl CiPlan {
    /// Whether anything is wanted for another reason than that it is awaited.
    fn owed(&self) -> bool {
        self.wanted.len() > self.awaited.len()
    }
}

fn plan_ci_reads(
    state: &RunnerState,
    project: &instrukt_core::ids::ProjectSlug,
    observed: &sources::MainObservation,
    dependencies: Option<Vec<(String, CommitSha)>>,
    awaited: BTreeSet<CommitSha>,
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
    let mut git_found_new_deps = Vec::new();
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
                git_found_new_deps.push((branch.clone(), sha.clone()));
            }
        }
        // Only drop stale owed commits when dependency discovery succeeded; a
        // failed dependency read must leave owed dependency commits intact.
        trigger
            .owed
            .ci_commits
            .retain(|sha| active_commits.contains(sha));
    }

    let owed: BTreeSet<CommitSha> = if trigger.sweep {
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
    let wanted = owed.union(&awaited).cloned().collect();
    let awaited = awaited.difference(&owed).cloned().collect();
    CiPlan {
        read_heads,
        dependencies,
        git_found_new_deps,
        active_commits,
        wanted,
        awaited,
    }
}

pub(super) struct PassRuntime<'a> {
    pub(super) state: &'a RunnerState,
    pub(super) log: &'a DbEventLog,
    pub(super) gate: &'a instrukt_outside::Gate,
    pub(super) clock: &'a dyn Fn() -> Timestamp,
    pub(super) events_admitted: bool,
    pub(super) ingress_url: Option<&'a str>,
    pub(super) is_reacting_computer: bool,
}

/// The project's GitHub pass: canonical, candidate and dependency heads read
/// in one conditional pass when triggered, and what they found appended.
/// Returns `true` when every scheduled GitHub read completed without error or
/// deferral.
pub(super) fn github_pass(
    cx: &RunnerContext<'_>,
    runtime: &PassRuntime<'_>,
    considered: &Considered,
    candidate_obs: CandidateObservation<'_>,
    trigger: &mut RoundTrigger<'_>,
) -> bool {
    let PassRuntime {
        state,
        log,
        gate,
        clock,
        events_admitted,
        ingress_url,
        is_reacting_computer,
    } = *runtime;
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

    let has_dependencies = dependencies.as_ref().is_some_and(|deps| !deps.is_empty());
    if !has_dependencies {
        trigger.owed.dependency_listing = false;
    }
    let webhook_standing = _webhook_recovery::step(
        &_webhook_recovery::WebhookStepContext {
            cx,
            state,
            gate,
            clock,
            project: &project.slug,
            project_config: &considered.config,
            api_url: &api_url,
            repository: &repository,
            events_admitted,
            ingress_url,
            is_reacting_computer,
            service: trigger.service,
            sweep: trigger.sweep,
            ping_received: trigger.notices.ping || std::mem::take(&mut trigger.owed.ping),
            now,
        },
        &mut trigger.owed.webhook_recovery,
    );

    let dep_target = _dependency_updates::DependencyPullsTarget {
        project: &project.slug,
        api_url: &api_url,
        repository: &repository,
    };
    let Awaited {
        commits: awaited,
        listed,
    } = if webhook_standing.is_connected() && !trigger.sweep {
        Awaited::default()
    } else {
        ask_awaited(
            cx,
            runtime,
            considered,
            &candidate_obs,
            &dep_target,
            dependencies.as_deref().unwrap_or_default(),
            trigger,
        )
    };

    // Single-owner local planners built once before `port.readiness` and
    // consumed directly by `ci_read` and `review::pass`.
    let ci_plan = plan_ci_reads(
        state,
        &project.slug,
        observed,
        dependencies,
        awaited,
        trigger,
    );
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
    let dep_listing_owed = if !has_dependencies {
        false
    } else if trigger.sweep
        || !trigger.notices.pull_requests.is_empty()
        || trigger.owed.dependency_listing
    {
        true
    } else if !listed && !ci_plan.git_found_new_deps.is_empty() {
        match crate::review::load_cached_open_pulls(state, &project.slug) {
            Ok(cached) => {
                let matched = _dependency_updates::match_dependency_pulls(&cached, &repository);
                ci_plan
                    .git_found_new_deps
                    .iter()
                    .any(|pair| !matched.contains_key(pair))
            }
            Err(_) => true,
        }
    } else {
        false
    };
    let ci_owed = ci_plan.owed();
    let review_owed = prepared_review
        .as_ref()
        .is_some_and(|prepared| prepared.github_owed);
    if !ci_owed && !review_owed && !dep_listing_owed {
        let unmet = considered.review && trigger.owed.review_readiness_unmet;
        let ci_outcome = ci_read(
            cx,
            state,
            log,
            considered,
            observed,
            ci_plan,
            considered.review && !unmet,
            gate_hold,
            trigger,
            &api_url,
            &repository,
            gate,
            clock,
            now,
        );
        let review_ok = if !considered.review || unmet {
            true
        } else if let Some(prepared) = prepared_review {
            crate::review::pass(
                cx,
                state,
                log,
                considered,
                observed.candidate.as_ref(),
                "",
                &api_url,
                &repository,
                prepared,
                false,
                trigger,
                gate,
                clock,
            )
            .completed
        } else {
            true
        };
        return ci_outcome.completed && review_ok;
    }
    if let Some(wait) = gate.waiting(&ci::source_gate_key(&project.slug)) {
        trigger.owed.retain_notices(trigger.notices, trigger.sweep);
        trigger
            .owed
            .ci_commits
            .extend(ci_plan.wanted.iter().cloned());
        if dep_listing_owed {
            trigger.owed.dependency_listing = true;
        }
        // Still allow purely local candidate reassessment against cached state
        // without issuing any GitHub credentials or requests.
        let local_plan = CiPlan {
            wanted: BTreeSet::new(),
            ..ci_plan
        };
        let unmet = considered.review && trigger.owed.review_readiness_unmet;
        let _ = ci_read(
            cx,
            state,
            log,
            considered,
            observed,
            local_plan,
            considered.review && !unmet,
            gate_hold,
            trigger,
            &api_url,
            &repository,
            gate,
            clock,
            now,
        );
        tracing::debug!(event = "ci_app_deferred", project = %project.slug, until = %wait.at());
        return false;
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
    let ci_outcome = ci_read(
        cx,
        state,
        log,
        considered,
        observed,
        ci_plan,
        readiness.as_ref().is_some_and(gates_ci),
        gate_hold,
        trigger,
        &api_url,
        &repository,
        gate,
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
    let (review_ok, mut dep_pulls, mut pulls_refreshed, allow_standalone_dep_pulls) =
        match readiness {
            Some(instrukt_core::interfaces::ReviewReadiness::Met { observation }) => {
                trigger.owed.review_readiness_unmet = false;
                if let Some(prepared) = prepared_review {
                    let outcome = crate::review::pass(
                        cx,
                        state,
                        log,
                        considered,
                        observed.candidate.as_ref(),
                        observation.token(),
                        &api_url,
                        &repository,
                        prepared,
                        dep_listing_owed,
                        trigger,
                        gate,
                        clock,
                    );
                    if outcome.pulls.is_some() {
                        trigger.owed.dependency_listing = false;
                    } else if dep_listing_owed {
                        trigger.owed.dependency_listing = true;
                    }
                    (
                        outcome.completed,
                        outcome.pulls,
                        outcome.pulls_refreshed,
                        false,
                    )
                } else {
                    (true, None, false, true)
                }
            }
            Some(instrukt_core::interfaces::ReviewReadiness::Unmet(finding)) => {
                trigger.owed.review_readiness_unmet = true;
                tracing::warn!(event = "review_readiness_unmet", project = %project.slug, finding = %finding);
                (true, None, false, true)
            }
            Some(instrukt_core::interfaces::ReviewReadiness::CannotAsk(cause)) => {
                trigger
                    .owed
                    .retain_review_notices(trigger.notices, trigger.sweep);
                if dep_listing_owed {
                    trigger.owed.dependency_listing = true;
                }
                tracing::warn!(event = "review_readiness_unavailable", project = %project.slug, cause = %cause);
                (false, None, false, false)
            }
            None => {
                if considered.review {
                    trigger
                        .owed
                        .retain_review_notices(trigger.notices, trigger.sweep);
                    if dep_listing_owed {
                        trigger.owed.dependency_listing = true;
                    }
                    (false, None, false, false)
                } else {
                    (true, None, false, true)
                }
            }
        };

    let mut dep_pulls_ok = true;
    if has_dependencies && allow_standalone_dep_pulls {
        if dep_listing_owed {
            match _dependency_updates::fetch_pulls(
                cx,
                state,
                &dep_target,
                PullsAsked::ForDependencies,
                gate,
                clock,
                now,
            ) {
                PullsFetch::Fetched(pulls) => {
                    trigger.owed.dependency_listing = false;
                    dep_pulls = Some(pulls);
                    pulls_refreshed = true;
                }
                PullsFetch::Refused => {
                    trigger.owed.dependency_listing = false;
                }
                PullsFetch::Transient => {
                    trigger.owed.dependency_listing = true;
                    dep_pulls_ok = false;
                }
            }
        } else if !ci_outcome.results.is_empty() || trigger.sweep {
            dep_pulls = crate::review::load_cached_open_pulls(state, &project.slug).ok();
        }
    }

    if let Some(deps) = &ci_outcome.dependencies
        && !deps.is_empty()
        && (!ci_outcome.results.is_empty() || pulls_refreshed || trigger.sweep)
    {
        _dependency_updates::emit_dependency_updates(
            state,
            log,
            &_dependency_updates::DependencyEmitInput {
                target: dep_target,
                deps,
                ci_results: &ci_outcome.results,
                reviewer_bot: ci_outcome.reviewer_bot.as_ref(),
                pulls: dep_pulls.as_deref(),
                pulls_refreshed,
                sweep: trigger.sweep,
                now,
            },
        );
    }

    ci_outcome.completed && review_ok && dep_pulls_ok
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
) -> Option<ci::CommitChecks> {
    match ci::cached_commit_checks(state, project, api_url, repository, commit, reviewer) {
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
    reviewer: Option<&ci::ReviewerIdentity>,
) -> Option<ci::CandidateChecks> {
    match ci::cached_candidate_checks(
        state,
        project,
        api_url,
        repository,
        commit,
        canonical_branch,
        reviewer,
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

struct CiReadOutcome {
    completed: bool,
    results: BTreeMap<CommitSha, ci::CommitChecks>,
    reviewer_bot: Option<instrukt_core::github::Bot>,
    dependencies: Option<Vec<(String, CommitSha)>>,
}

/// The CI read of the GitHub pass: canonical, candidate and selected
/// dependency heads, consuming the pre-built [`CiPlan`]. Returns whether all
/// planned reads completed without deferral or error alongside the freshly
/// observed commit checks for downstream dependency-update evaluation.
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
    gate: &instrukt_outside::Gate,
    clock: &dyn Fn() -> Timestamp,
    now: Timestamp,
) -> CiReadOutcome {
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
        git_found_new_deps: _,
        active_commits,
        mut wanted,
        mut awaited,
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
        // Only prune commit validators when dependency discovery succeeded so a
        // failed discovery never evicts active dependency commit caches.
        if let Err(error) = ci::prune_inactive_commit_validators(
            state,
            &project.slug,
            api_url,
            repository,
            &active_commits,
        ) {
            tracing::warn!(
                event = "ci_validators_prune_failed",
                project = %project.slug,
                error = %error
            );
        }
    }
    if candidate.is_none() && head.is_none() && dependencies.as_ref().is_some_and(Vec::is_empty) {
        trigger.owed.ci_commits.clear();
        return CiReadOutcome {
            completed: true,
            results: BTreeMap::new(),
            reviewer_bot: None,
            dependencies,
        };
    }

    // On a project admitted for automatic review, the reviewer bot's review
    // status is no CI result: classification must tell it apart, or the
    // read waits. `identities()` reads local configuration only (no GitHub
    // call), so resolving it before the `wanted.is_empty()` fast path also
    // enables local candidate-gate re-evaluation against cached CI state.
    let (review, reviewer) = if review_gate {
        let Some(port) = &cx.wiring.review else {
            trigger.owed.owe_ci(wanted, &awaited);
            tracing::warn!(event = "review_unavailable", project = %project.slug, cause = "work's automatic review capability unavailable");
            return CiReadOutcome {
                completed: false,
                results: BTreeMap::new(),
                reviewer_bot: None,
                dependencies,
            };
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
                trigger.owed.owe_ci(wanted, &awaited);
                tracing::warn!(event = "review_identities_unreadable", project = %project.slug, error = %error);
                return CiReadOutcome {
                    completed: false,
                    results: BTreeMap::new(),
                    reviewer_bot: None,
                    dependencies,
                };
            }
        }
    } else {
        (None, None)
    };
    let reviewer_bot = reviewer.as_ref().map(|r| &r.bot);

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
                reviewer.as_ref(),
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
                    }),
                    Err(error) => {
                        tracing::warn!(event = "review_verdict_unreadable", project = %project.slug, error = %error);
                        return CiReadOutcome {
                            completed: false,
                            results: BTreeMap::new(),
                            reviewer_bot: reviewer_bot.cloned(),
                            dependencies,
                        };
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
        return CiReadOutcome {
            completed: true,
            results: BTreeMap::new(),
            reviewer_bot: reviewer_bot.cloned(),
            dependencies,
        };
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
        ) {
            Some(cached) => cached_head_state = Some(cached.state),
            None => {
                wanted.insert(main_head.clone());
                if awaited.contains(cand) {
                    awaited.insert(main_head.clone());
                }
            }
        }
    }

    let Some(credentials) = &cx.wiring.github_credentials else {
        tracing::warn!(event="ci_app_unavailable",project=%project.slug,cause="work credential capability unavailable");
        trigger.owed.owe_ci(wanted, &awaited);
        return CiReadOutcome {
            completed: false,
            results: BTreeMap::new(),
            reviewer_bot: reviewer_bot.cloned(),
            dependencies,
        };
    };
    // Issuance dates GitHub's answers from the moment it begins, so it reads
    // the clock then, not when this wake began: discovery above may have
    // spent seconds on the network.
    let credential = match credentials.credential(repository, github::Operation::Observe, clock()) {
        Ok(credential) => credential,
        Err(error) => {
            if let github::AppError::RateLimited { until: Some(until) } = &error {
                ci::defer_source(gate, &project.slug, repository, *until);
            }
            trigger.owed.ci_failed(!matches!(
                error,
                github::AppError::RateLimited { .. } | github::AppError::Unreachable
            ));
            tracing::warn!(event="ci_app_unavailable",project=%project.slug,error=%error);
            trigger.owed.owe_ci(wanted, &awaited);
            return CiReadOutcome {
                completed: false,
                results: BTreeMap::new(),
                reviewer_bot: reviewer_bot.cloned(),
                dependencies,
            };
        }
    };
    let mut client = CiClient::new(
        api_url,
        repository,
        credential.token().to_owned(),
        state,
        &project.slug,
        gate,
    )
    .with_meter(cx.meter);
    if let Some(reviewer) = reviewer.clone() {
        client = client.with_reviewer(reviewer);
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
                    trigger.owed.ci_failed(err.refused());
                    (Some(ci::CandidateRequirements::Unavailable), !err.refused())
                }
                None => (None, false),
            };

            // Persist durable `read_heads` strictly off the network after the
            // read completed, skipping rows whose recorded head already matches.
            // A candidate whose policy could not be read stays owed and does
            // not advance its `read_heads` row, unless GitHub refused it: then
            // only a repair changes the answer, and the sweep asks again.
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
                trigger
                    .owed
                    .owe_ci(BTreeSet::from([cand.clone()]), &awaited);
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
                    reviewer.as_ref(),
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
                        }),
                        Err(error) => {
                            tracing::warn!(event = "review_verdict_unreadable", project = %project.slug, error = %error);
                            return CiReadOutcome {
                                completed: false,
                                results,
                                reviewer_bot: reviewer_bot.cloned(),
                                dependencies,
                            };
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
            CiReadOutcome {
                completed: !policy_failed,
                results,
                reviewer_bot: reviewer_bot.cloned(),
                dependencies,
            }
        }
        Ok(CiRead::Deferred(until)) => {
            trigger.owed.owe_ci(wanted, &awaited);
            tracing::debug!(event = "ci_poll_deferred", project = %project.slug, until = %until);
            CiReadOutcome {
                completed: false,
                results: BTreeMap::new(),
                reviewer_bot: reviewer_bot.cloned(),
                dependencies,
            }
        }
        Err(err) => {
            report_ci_error(credentials.as_ref(), repository, &project.slug, &err);
            trigger.owed.ci_failed(err.refused());
            trigger.owed.owe_ci(wanted, &awaited);
            CiReadOutcome {
                completed: false,
                results: BTreeMap::new(),
                reviewer_bot: reviewer_bot.cloned(),
                dependencies,
            }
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
