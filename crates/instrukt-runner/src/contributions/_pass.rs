//! Serving-runner pass for outside contribution intake: local preparation,
//! cold observation restore, classification over the shared pull-request
//! listing, checkout-free isolated comparison, check publication, and durable
//! coordinate updates (`project/instrukt/spec/feature/runner/outside-contributions`).

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::config::ContributionBar;
use instrukt_core::git::{self, ComparisonLimits};
use instrukt_core::ids::{CommitSha, ProjectSlug};
use jiff::Timestamp;

use super::_advice::{self, AdviceRunContext};
use super::_bar::{ComparisonDigestInput, comparison_digest};
use super::_checks::{self, CheckPublishContext};
use super::_comparison::{
    ClassificationContext, ComparedContribution, ContributionPullClass, OutsidePullCandidate,
    classify_pull, compare_candidate,
};
use crate::interfaces::{ContributionGitHub, ContributionScreening};
use crate::review::PullObservation;
use crate::runner::{Considered, RoundTrigger, RunnerContext};
use crate::state::{
    ContributionObservationRecord, PublishedCheckState, PublishedContributionCheck,
    ReadSubjectKind, RunnerState, check_record_expired, contribution_check_key,
    contribution_observation_key, delete_contribution_observation,
    load_project_contribution_checks, load_project_contribution_observations, load_read_heads,
    prune_read_heads, read_heads_need_prune, touch_contribution_checks_last_seen,
    upsert_contribution_observation,
};

/// Local preparation result for one project's outside-contribution pass,
/// computed before any GitHub readiness check or HTTP call.
pub(crate) struct PreparedContributions {
    /// True when intake is admitted on this project, this computer is the
    /// designated serving computer, raw GitHub webhook routes are clear, and
    /// the contribution GitHub port is wired.
    pub(crate) active: bool,
    /// True when GitHub observation, comparison, or check work is owed on this round.
    pub(crate) github_owed: bool,
    pub(crate) bar: Option<ContributionBar>,
    pub(crate) cached_observation: Option<PullObservation>,
    pub(crate) persisted: BTreeMap<u64, ContributionObservationRecord>,
    pub(crate) published_checks: BTreeMap<CommitSha, PublishedContributionCheck>,
    pub(crate) checks_unreadable: bool,
    pub(crate) read_heads: BTreeMap<(ReadSubjectKind, String), CommitSha>,
}

impl PreparedContributions {
    pub(crate) fn inactive() -> Self {
        Self {
            active: false,
            github_owed: false,
            bar: None,
            cached_observation: None,
            persisted: BTreeMap::new(),
            published_checks: BTreeMap::new(),
            checks_unreadable: false,
            read_heads: BTreeMap::new(),
        }
    }

    pub(crate) fn take_cached_observation(&mut self) -> Option<PullObservation> {
        self.cached_observation.take()
    }
}

/// Output of one outside-contribution observation and comparison pass.
#[derive(Debug, Default)]
pub(crate) struct ContributionPassResult {
    /// Newly compared or refreshed outside pull requests in this pass.
    pub(crate) compared: Vec<ComparedContribution>,
    /// Already-current outside pull requests reused from durable observations
    /// without re-fetching Git objects.
    pub(crate) unchanged: Vec<ContributionObservationRecord>,
    /// Outside pull requests whose comparison could not finish, with their head SHA.
    pub(crate) incomplete_pull_shas: BTreeMap<u64, CommitSha>,
    /// Pull requests whose classification lacked required identity/metadata.
    pub(crate) unresolved_pull_shas: Vec<(Option<u64>, Option<CommitSha>, String)>,
    /// SHAs whose previously observed outside PR left the active outside set
    /// in this pass (requiring check re-aggregation or transition to neutral).
    pub(crate) removed_shas: BTreeSet<CommitSha>,
    /// Observed heads belonging to non-outside PRs (trusted, dependency bot,
    /// own App bot, or todo-owned) for neutral check publication.
    pub(crate) non_outside_heads: BTreeSet<CommitSha>,
    /// True when every applicable pull request was classified, compared, and
    /// had its check run published without transient or incomplete errors.
    pub(crate) completed: bool,
}

/// Pure local preparation (zero GitHub HTTP, zero credentials): checks whether
/// this computer serves outside contribution intake for `considered`, restores
/// durable current coordinates from `read_heads` (`ReadSubjectKind::Contribution`),
/// and decides whether GitHub work is owed on this round.
pub(crate) fn prepare(
    cx: &RunnerContext<'_>,
    state: &RunnerState,
    considered: &Considered,
    candidate: Option<&CommitSha>,
    repository: &str,
    raw_route_ready: bool,
    trigger: &RoundTrigger<'_>,
) -> PreparedContributions {
    if !raw_route_ready {
        return PreparedContributions::inactive();
    }
    let instrukt_core::config::ContributionAdmission::Admitted {
        bar,
        serving_computer,
        ..
    } = &considered.contributions
    else {
        return PreparedContributions::inactive();
    };
    if cx.wiring.contributions.is_none() {
        tracing::warn!(
            event = "contributions_unavailable",
            project = %considered.project.slug,
            cause = "work's outside-contribution capability unavailable"
        );
        return PreparedContributions::inactive();
    }
    match instrukt_core::machine::machine_id(cx.home) {
        Ok(local) if local == *serving_computer => {}
        Ok(_) => return PreparedContributions::inactive(),
        Err(error) => {
            tracing::warn!(
                event = "contribution_machine_id_unreadable",
                project = %considered.project.slug,
                error = %error
            );
            return PreparedContributions::inactive();
        }
    }

    let persisted = load_persisted_for_repo(state, &considered.project.slug, repository);
    let (published_checks, checks_unreadable) =
        load_published_checks_for_repo(state, &considered.project.slug, repository);
    let (read_heads, read_heads_unreadable) = match load_read_heads(state, &considered.project.slug)
    {
        Ok(heads) => (heads, false),
        Err(error) => {
            tracing::warn!(
                event = "contribution_read_heads_unreadable",
                project = %considered.project.slug,
                error = %error
            );
            (BTreeMap::new(), true)
        }
    };
    let candidate_needs_neutral = candidate.is_some_and(|sha| {
        !persisted.values().any(|rec| &rec.head_sha == sha)
            && !published_checks
                .get(sha)
                .is_some_and(PublishedContributionCheck::is_neutral)
    });
    let trigger_owed = trigger.sweep
        || !trigger.notices.pull_requests.is_empty()
        || trigger.owed.contributions_listing
        || !trigger.owed.contribution_pulls.is_empty()
        || trigger.owed.contributions_readiness_unmet
        || read_heads_unreadable
        || checks_unreadable
        || candidate_needs_neutral;

    if trigger_owed {
        return PreparedContributions {
            active: true,
            github_owed: true,
            bar: Some((**bar).clone()),
            cached_observation: None,
            persisted,
            published_checks,
            checks_unreadable,
            read_heads,
        };
    }

    let cached_observation = match crate::review::load_cached_pulls(state, &considered.project.slug)
    {
        Ok(observation) => observation,
        Err(error) => {
            tracing::warn!(
                event = "contributions_cached_pulls_unreadable",
                project = %considered.project.slug,
                error = %error
            );
            return PreparedContributions {
                active: true,
                github_owed: true,
                bar: Some((**bar).clone()),
                cached_observation: None,
                persisted,
                published_checks,
                checks_unreadable,
                read_heads,
            };
        }
    };

    let github_owed = cached_needs_work(
        cx.wiring.contributions.as_deref(),
        &considered.project.slug,
        repository,
        bar,
        &cached_observation,
        &persisted,
        &published_checks,
    );

    PreparedContributions {
        active: true,
        github_owed,
        bar: Some((**bar).clone()),
        cached_observation: Some(cached_observation),
        persisted,
        published_checks,
        checks_unreadable,
        read_heads,
    }
}

fn load_published_checks_for_repo(
    state: &RunnerState,
    project: &ProjectSlug,
    repository: &str,
) -> (BTreeMap<CommitSha, PublishedContributionCheck>, bool) {
    match load_project_contribution_checks(state, project) {
        Ok(rows) => (
            rows.into_iter()
                .filter(|row| row.repository.eq_ignore_ascii_case(repository))
                .map(|row| (row.head_sha.clone(), row))
                .collect(),
            false,
        ),
        Err(error) => {
            tracing::warn!(
                event = "contribution_checks_unreadable",
                project = %project,
                error = %error
            );
            (BTreeMap::new(), true)
        }
    }
}

fn load_persisted_for_repo(
    state: &RunnerState,
    project: &ProjectSlug,
    repository: &str,
) -> BTreeMap<u64, ContributionObservationRecord> {
    match load_project_contribution_observations(state, project) {
        Ok(rows) => rows
            .into_iter()
            .filter(|row| row.repository.eq_ignore_ascii_case(repository))
            .map(|row| (row.pull_request, row))
            .collect(),
        Err(error) => {
            tracing::warn!(
                event = "contribution_observations_unreadable",
                project = %project,
                error = %error
            );
            BTreeMap::new()
        }
    }
}

fn cached_needs_work(
    port: Option<&dyn ContributionGitHub>,
    project: &ProjectSlug,
    repository: &str,
    bar: &ContributionBar,
    observation: &PullObservation,
    persisted: &BTreeMap<u64, ContributionObservationRecord>,
    published_checks: &BTreeMap<CommitSha, PublishedContributionCheck>,
) -> bool {
    let Some(port) = port else {
        return false;
    };
    let Ok(identity) = port.project_identity() else {
        return true;
    };
    let Ok(todo_pulls) = port.todo_pulls(project) else {
        return true;
    };
    let Ok(settled_pulls) = port.settled_pulls(project, repository) else {
        return true;
    };
    let ctx = ClassificationContext {
        todo_pulls: &todo_pulls,
        settled_pulls: &settled_pulls,
        own_app_bots: &identity.configured_bots,
    };
    let mut active_outside = BTreeSet::new();
    let mut non_outside_heads = BTreeSet::new();
    for pull in &observation.pulls {
        match classify_pull(&pull.raw, repository, bar, &ctx) {
            ContributionPullClass::Outside(candidate) => {
                active_outside.insert(candidate.number);
                let existing = persisted.get(&candidate.number);
                let check_uncertain = published_checks
                    .get(&candidate.head)
                    .is_some_and(|rec| matches!(rec.state, PublishedCheckState::Uncertain));
                if !observation_matches_candidate(existing, repository, &candidate, bar)
                    || check_uncertain
                    || existing.is_none_or(|rec| {
                        rec.check_run_id.is_none() || (rec.bar_passed && rec.offer.is_none())
                    })
                {
                    return true;
                }
            }
            ContributionPullClass::Unresolved { .. } => return true,
            ContributionPullClass::TodoOwned { .. }
            | ContributionPullClass::DependencyBot { .. }
            | ContributionPullClass::OwnAppBot { .. }
            | ContributionPullClass::TrustedSameRepo { .. } => {
                if let Some(sha) = &pull.head_sha {
                    non_outside_heads.insert(sha.clone());
                }
            }
            ContributionPullClass::Draft | ContributionPullClass::Settled { .. } => {}
        }
    }
    if persisted.keys().any(|pr| !active_outside.contains(pr)) {
        return true;
    }
    non_outside_heads.iter().any(|sha| {
        !persisted.values().any(|rec| &rec.head_sha == sha)
            && !published_checks
                .get(sha)
                .is_some_and(PublishedContributionCheck::is_neutral)
    })
}

fn observation_matches_candidate(
    existing: Option<&ContributionObservationRecord>,
    repository: &str,
    candidate: &OutsidePullCandidate,
    bar: &ContributionBar,
) -> bool {
    let Some(existing) = existing else {
        return false;
    };
    if existing.head_sha != candidate.head || existing.target_branch != candidate.target_branch {
        return false;
    }
    let expected_digest = comparison_digest(&ComparisonDigestInput {
        repository,
        pull_number: candidate.number,
        head: &candidate.head,
        target_branch: &candidate.target_branch,
        merge_base: &existing.comparison_base_sha,
        title: &candidate.title,
        body: &candidate.body,
        bar,
    });
    existing.comparison_digest == expected_digest
}

/// Inputs for one outside-contribution observation, comparison, check, and
/// owner-advice pass.
pub(crate) struct ContributionPassInputs<'a> {
    pub(crate) state: &'a RunnerState,
    pub(crate) considered: &'a Considered,
    pub(crate) candidate: Option<&'a CommitSha>,
    pub(crate) repository: &'a str,
    pub(crate) pulls: &'a PullObservation,
    pub(crate) port: &'a dyn ContributionGitHub,
    pub(crate) screening: Option<&'a dyn ContributionScreening>,
    pub(crate) meter: &'a instrukt_outside::CallMeter,
    pub(crate) read_token: Option<&'a str>,
    pub(crate) now: Timestamp,
    pub(crate) clock: &'a dyn Fn() -> Timestamp,
}

/// Executes outside-contribution classification, checkout-free isolated
/// comparison, project-App check-run publication, and owner-advice publication
/// over the shared `PullObservation`, updating `read_heads`
/// (`ReadSubjectKind::Contribution`) and leaving unresolved or incomplete pull
/// requests owed.
pub(crate) fn pass(
    inputs: &ContributionPassInputs<'_>,
    mut prepared: PreparedContributions,
    trigger: &mut RoundTrigger<'_>,
) -> ContributionPassResult {
    let ContributionPassInputs {
        state,
        considered,
        candidate,
        repository,
        pulls,
        port,
        screening,
        meter,
        read_token,
        now,
        clock,
    } = *inputs;
    let project = &considered.project.slug;
    let Some(bar) = prepared.bar.take() else {
        return ContributionPassResult {
            completed: true,
            ..Default::default()
        };
    };

    let identity = match port.project_identity() {
        Ok(identity) => identity,
        Err(error) => {
            tracing::warn!(event = "contributions_identity_unreadable", project = %project, error = %error);
            trigger
                .owed
                .retain_contribution_notices(trigger.notices, trigger.sweep);
            return ContributionPassResult {
                completed: false,
                ..Default::default()
            };
        }
    };
    let todo_pulls = match port.todo_pulls(project) {
        Ok(pulls) => pulls,
        Err(error) => {
            tracing::warn!(event = "contributions_todo_pulls_unreadable", project = %project, error = %error);
            trigger
                .owed
                .retain_contribution_notices(trigger.notices, trigger.sweep);
            return ContributionPassResult {
                completed: false,
                ..Default::default()
            };
        }
    };
    let settled_pulls = match port.settled_pulls(project, repository) {
        Ok(pulls) => pulls,
        Err(error) => {
            tracing::warn!(event = "contributions_settled_pulls_unreadable", project = %project, error = %error);
            trigger
                .owed
                .retain_contribution_notices(trigger.notices, trigger.sweep);
            return ContributionPassResult {
                completed: false,
                ..Default::default()
            };
        }
    };

    let ctx = ClassificationContext {
        todo_pulls: &todo_pulls,
        settled_pulls: &settled_pulls,
        own_app_bots: &identity.configured_bots,
    };

    let mut active_outside: BTreeMap<u64, OutsidePullCandidate> = BTreeMap::new();
    let mut result = ContributionPassResult {
        completed: true,
        ..Default::default()
    };

    for pull in &pulls.pulls {
        match classify_pull(&pull.raw, repository, &bar, &ctx) {
            ContributionPullClass::Outside(candidate_pr) => {
                active_outside.insert(candidate_pr.number, candidate_pr);
            }
            ContributionPullClass::Unresolved { number, reason } => {
                tracing::warn!(
                    event = "contribution_pull_unresolved",
                    project = %project,
                    pull = number,
                    reason = %reason
                );
                if let Some(pr) = number {
                    trigger.owed.contribution_pulls.insert(pr);
                } else {
                    trigger.owed.contributions_listing = true;
                }
                result
                    .unresolved_pull_shas
                    .push((number, pull.head_sha.clone(), reason));
                result.completed = false;
            }
            ContributionPullClass::Draft => {}
            ContributionPullClass::Settled { .. } => {}
            ContributionPullClass::TodoOwned { .. }
            | ContributionPullClass::DependencyBot { .. }
            | ContributionPullClass::OwnAppBot { .. }
            | ContributionPullClass::TrustedSameRepo { .. } => {
                if let Some(sha) = pull.head_sha.clone() {
                    result.non_outside_heads.insert(sha);
                }
            }
        }
    }

    // Prune durable coordinates for pull requests that left the active outside
    // set and remember their SHAs so shared-SHA checks recompute.
    let stale_prs: Vec<(u64, CommitSha)> = prepared
        .persisted
        .iter()
        .filter(|(pr, _)| !active_outside.contains_key(pr))
        .map(|(pr, rec)| (*pr, rec.head_sha.clone()))
        .collect();
    for (stale_pr, stale_sha) in stale_prs {
        if let Err(error) = delete_contribution_observation(state, project, repository, stale_pr) {
            tracing::warn!(
                event = "contribution_observation_prune_failed",
                project = %project,
                pull = stale_pr,
                error = %error
            );
            result.completed = false;
        }
        prepared.persisted.remove(&stale_pr);
        result.removed_shas.insert(stale_sha);
        trigger.owed.contribution_pulls.remove(&stale_pr);
    }

    // Record when each currently observed SHA (any open pull request or the
    // active integrate candidate) was last seen, and retain per-SHA check
    // records until more than 30 days after a SHA was last seen as an observed
    // head so close/reopen and force-push-back transitions update in place.
    let mut observed_shas: BTreeSet<CommitSha> = BTreeSet::new();
    for pull in &pulls.pulls {
        if let Some(sha) = &pull.head_sha {
            observed_shas.insert(sha.clone());
        }
    }
    if let Some(cand) = candidate {
        observed_shas.insert(cand.clone());
    }

    let shas_to_touch: Vec<CommitSha> = observed_shas
        .iter()
        .filter(|sha| {
            prepared
                .published_checks
                .get(*sha)
                .is_some_and(|rec| rec.last_seen_at < now)
        })
        .cloned()
        .collect();
    if !shas_to_touch.is_empty() {
        match touch_contribution_checks_last_seen(state, project, repository, &shas_to_touch, now) {
            Ok(()) => {
                for sha in &shas_to_touch {
                    if let Some(rec) = prepared.published_checks.get_mut(sha) {
                        rec.last_seen_at = now;
                    }
                }
            }
            Err(error) => {
                tracing::warn!(
                    event = "contribution_check_last_seen_update_failed",
                    project = %project,
                    error = %error
                );
            }
        }
    }

    let mut live_keys: BTreeSet<String> = active_outside
        .keys()
        .map(|pr| contribution_observation_key(repository, *pr))
        .collect();
    for sha in &observed_shas {
        live_keys.insert(contribution_check_key(repository, sha));
    }
    for (sha, rec) in &prepared.published_checks {
        if !check_record_expired(rec.last_seen_at, now) {
            live_keys.insert(contribution_check_key(repository, sha));
        }
    }
    if !prepared.checks_unreadable
        && read_heads_need_prune(
            &prepared.read_heads,
            ReadSubjectKind::Contribution,
            &live_keys,
        )
        && let Err(error) =
            prune_read_heads(state, project, ReadSubjectKind::Contribution, &live_keys)
    {
        tracing::warn!(
            event = "contribution_read_heads_prune_failed",
            project = %project,
            error = %error
        );
    }

    // Determine which outside PRs need fresh isolated comparison:
    // - new, changed digest, or explicitly owed PRs;
    // - any failing sibling PR sharing a SHA with a changed/removed/missing-check PR,
    //   so per-SHA aggregation always reports exact deterministic misses.
    let mut needs_compare: BTreeSet<u64> = BTreeSet::new();
    let mut dirty_shas: BTreeSet<CommitSha> = result.removed_shas.clone();
    for (pull_number, cand_pr) in &active_outside {
        let existing = prepared.persisted.get(pull_number);
        let explicitly_owed = trigger.owed.contribution_pulls.contains(pull_number);
        let missing_check_for_fail =
            existing.is_some_and(|rec| !rec.bar_passed && rec.check_run_id.is_none());
        let missing_offer_for_pass =
            existing.is_some_and(|rec| rec.bar_passed && rec.offer.is_none());
        if explicitly_owed
            || missing_check_for_fail
            || missing_offer_for_pass
            || !observation_matches_candidate(existing, repository, cand_pr, &bar)
        {
            needs_compare.insert(*pull_number);
            dirty_shas.insert(cand_pr.head.clone());
        }
    }
    for (pull_number, cand_pr) in &active_outside {
        if dirty_shas.contains(&cand_pr.head)
            && prepared
                .persisted
                .get(pull_number)
                .is_some_and(|rec| !rec.bar_passed)
        {
            needs_compare.insert(*pull_number);
        }
    }

    let remote_url = if needs_compare.is_empty() {
        None
    } else {
        match git::comparison_remote_url(&considered.project.root, repository) {
            Ok(url) => Some(url),
            Err(error) => {
                tracing::warn!(
                    event = "contribution_remote_unresolved",
                    project = %project,
                    error = %error
                );
                for pr in &needs_compare {
                    if let Some(cand_pr) = active_outside.get(pr) {
                        result
                            .incomplete_pull_shas
                            .insert(*pr, cand_pr.head.clone());
                    }
                    trigger.owed.contribution_pulls.insert(*pr);
                }
                result.completed = false;
                None
            }
        }
    };

    let mut current_records = prepared.persisted;
    for (pull_number, cand_pr) in active_outside {
        if !needs_compare.contains(&pull_number) {
            if let Some(record) = current_records.get(&pull_number) {
                result.unchanged.push(record.clone());
            }
            continue;
        }
        let Some(remote_url) = remote_url.as_deref() else {
            continue;
        };
        let existing = current_records.get(&pull_number);
        let cand_head = cand_pr.head.clone();
        match compare_candidate(
            remote_url,
            repository,
            cand_pr,
            &bar,
            read_token,
            ComparisonLimits::default(),
        ) {
            Ok(compared) => {
                let same_digest = existing
                    .is_some_and(|prev| prev.comparison_digest == compared.comparison_digest);
                let same_head =
                    existing.is_some_and(|prev| prev.head_sha == compared.candidate.head);
                let record = ContributionObservationRecord {
                    project: project.clone(),
                    repository: repository.to_owned(),
                    pull_request: pull_number,
                    comparison_digest: compared.comparison_digest.clone(),
                    head_sha: compared.comparison.head.clone(),
                    comparison_base_sha: compared.comparison.merge_base.clone(),
                    target_branch: compared.candidate.target_branch.clone(),
                    source_url: compared.candidate.source_url.clone(),
                    contributor_login: compared.candidate.contributor_login.clone(),
                    bar_passed: compared.evaluation.passed(),
                    check_run_id: if same_head {
                        existing.and_then(|prev| prev.check_run_id)
                    } else {
                        None
                    },
                    offer: if same_digest {
                        existing.and_then(|prev| prev.offer.clone())
                    } else {
                        None
                    },
                    updated_at: now,
                };
                if let Err(error) = upsert_contribution_observation(state, &record) {
                    tracing::warn!(
                        event = "contribution_observation_save_failed",
                        project = %project,
                        pull = pull_number,
                        error = %error
                    );
                    trigger.owed.contribution_pulls.insert(pull_number);
                    result.incomplete_pull_shas.insert(pull_number, cand_head);
                    result.completed = false;
                    continue;
                }
                tracing::info!(
                    event = "contribution_compared",
                    project = %project,
                    repository = %repository,
                    pull = pull_number,
                    head = %compared.comparison.head,
                    bar_passed = compared.evaluation.passed(),
                    changed_bytes = compared.evaluation.changed_bytes,
                );
                current_records.insert(pull_number, record);
                trigger.owed.contribution_pulls.remove(&pull_number);
                result.compared.push(compared);
            }
            Err(error) => {
                tracing::warn!(
                    event = "contribution_comparison_incomplete",
                    project = %project,
                    pull = pull_number,
                    error = %error
                );
                trigger.owed.contribution_pulls.insert(pull_number);
                result.incomplete_pull_shas.insert(pull_number, cand_head);
                result.completed = false;
            }
        }
    }

    // Publish aggregated `instrukt/contribution-bar` check runs on outside heads
    // and one `neutral` run on each new inapplicable project head.
    let mut published_checks = prepared.published_checks;
    let mut check_ctx = CheckPublishContext {
        state,
        project,
        repository,
        identity: &identity,
        port,
        candidate,
        published_checks: &mut published_checks,
        checks_unreadable: prepared.checks_unreadable,
        now,
        clock,
    };
    let checks_ok = _checks::publish_checks(&mut check_ctx, &result, &mut current_records);
    result.completed &= checks_ok;

    // Advance every bar-passing outside contribution without a confirmed offer
    // through screening, optional capability-free assessment, currency recheck,
    // and inert owner publication.
    if let Some(screening) = screening {
        let approvers: Vec<String> = considered
            .config
            .github_approvers()
            .unwrap_or_default()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let advice_ctx = AdviceRunContext {
            state,
            project,
            repository,
            bar: &bar,
            approvers: &approvers,
            identity: &identity,
            port,
            screening,
            meter,
            now,
            clock,
        };
        let advice_ok = _advice::run_advice_stage(
            &advice_ctx,
            &result.compared,
            &mut current_records,
            &mut trigger.owed.contribution_advice_progress,
            &mut trigger.owed.contribution_pulls,
        );
        result.completed &= advice_ok;
    }

    result
}
