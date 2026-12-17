//! Serving-runner pass for outside contribution intake: local preparation,
//! cold observation restore, classification over the shared pull-request
//! listing, checkout-free isolated comparison, and durable coordinate updates
//! (`project/instrukt/spec/feature/runner/outside-contributions`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use instrukt_core::config::ContributionBar;
use instrukt_core::git::{self, ComparisonLimits};
use instrukt_core::ids::{CommitSha, ProjectSlug};
use jiff::Timestamp;

use super::_bar::{ComparisonDigestInput, comparison_digest};
use super::_comparison::{
    ClassificationContext, ComparedContribution, ContributionPullClass, OutsidePullCandidate,
    classify_pull, compare_candidate,
};
use crate::interfaces::ContributionGitHub;
use crate::review::PullObservation;
use crate::runner::{Considered, RoundTrigger, RunnerContext};
use crate::state::{
    ContributionObservationRecord, ReadSubjectKind, RunnerState, delete_contribution_observation,
    load_project_contribution_observations, load_read_heads, prune_read_heads,
    read_heads_need_prune, record_read_heads, upsert_contribution_observation,
};

/// Local preparation result for one project's outside-contribution pass,
/// computed before any GitHub readiness check or HTTP call.
pub(crate) struct PreparedContributions {
    /// True when intake is admitted on this project, this computer is the
    /// designated serving computer, raw GitHub webhook routes are clear, and
    /// the contribution GitHub port is wired.
    pub(crate) active: bool,
    /// True when GitHub observation or comparison work is owed on this round.
    pub(crate) github_owed: bool,
    pub(crate) bar: Option<ContributionBar>,
    pub(crate) cached_observation: Option<PullObservation>,
    pub(crate) persisted: BTreeMap<u64, ContributionObservationRecord>,
}

impl PreparedContributions {
    pub(crate) fn inactive() -> Self {
        Self {
            active: false,
            github_owed: false,
            bar: None,
            cached_observation: None,
            persisted: BTreeMap::new(),
        }
    }

    pub(crate) fn take_cached_observation(&mut self) -> Option<PullObservation> {
        self.cached_observation.take()
    }
}

/// Output of one outside-contribution observation and comparison pass, ready
/// for check aggregation (Task 7) and owner advice (Task 8).
#[derive(Debug, Default)]
pub(crate) struct ContributionPassResult {
    /// Newly compared or refreshed outside pull requests in this pass.
    pub(crate) compared: Vec<ComparedContribution>,
    /// Already-current outside pull requests reused from durable observations
    /// without re-fetching Git objects.
    pub(crate) unchanged: Vec<ContributionObservationRecord>,
    /// Outside pull requests whose comparison could not finish and remain owed.
    pub(crate) incomplete_pulls: BTreeSet<u64>,
    /// Pull requests whose classification lacked required identity/metadata.
    pub(crate) unresolved_pulls: Vec<(Option<u64>, String)>,
    /// Observed heads belonging to non-outside PRs (trusted, dependency bot,
    /// own App bot, or todo-owned) for neutral check publication.
    pub(crate) non_outside_heads: BTreeSet<CommitSha>,
    /// True when every applicable pull request was classified and compared
    /// without transient or incomplete errors.
    pub(crate) completed: bool,
}

/// Pure local preparation (zero GitHub HTTP, zero credentials): checks whether
/// this computer serves outside contribution intake for `considered`, restores
/// durable current coordinates from `contribution_observations`, and decides
/// whether GitHub work is owed on this round.
pub(crate) fn prepare(
    cx: &RunnerContext<'_>,
    state: &RunnerState,
    considered: &Considered,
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
    let trigger_owed = trigger.sweep
        || !trigger.notices.pull_requests.is_empty()
        || trigger.owed.contributions_listing
        || !trigger.owed.contribution_pulls.is_empty()
        || trigger.owed.contributions_readiness_unmet;

    if trigger_owed {
        return PreparedContributions {
            active: true,
            github_owed: true,
            bar: Some((**bar).clone()),
            cached_observation: None,
            persisted,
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
    );

    PreparedContributions {
        active: true,
        github_owed,
        bar: Some((**bar).clone()),
        cached_observation: Some(cached_observation),
        persisted,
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
        trusted_bots: &[],
    };
    let mut active_outside = BTreeSet::new();
    for pull in &observation.pulls {
        match classify_pull(&pull.raw, repository, bar, &ctx) {
            ContributionPullClass::Outside(candidate) => {
                active_outside.insert(candidate.number);
                if !observation_matches_candidate(
                    persisted.get(&candidate.number),
                    repository,
                    &candidate,
                    bar,
                ) {
                    return true;
                }
            }
            ContributionPullClass::Unresolved { .. } => return true,
            _ => {}
        }
    }
    persisted.keys().any(|pr| !active_outside.contains(pr))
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

/// Resolves the remote URL for checkout-free isolated comparison: uses local
/// paths/file URLs and HTTP(S) origin URLs directly, and converts SSH GitHub
/// origins to HTTPS so isolated Git never inherits user SSH credentials.
pub(crate) fn comparison_remote_url(
    project_root: &Path,
    repository: &str,
) -> Result<String, String> {
    let raw = git::run(project_root, ["remote", "get-url", "origin"])
        .map_err(|error| format!("cannot read origin remote URL: {error}"))?;
    let trimmed = raw.trim();
    if trimmed.starts_with("file://")
        || trimmed.starts_with('/')
        || Path::new(trimmed).is_dir()
        || trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
    {
        Ok(trimmed.to_owned())
    } else {
        Ok(format!("https://github.com/{repository}.git"))
    }
}

/// Inputs for one outside-contribution observation and comparison pass.
pub(crate) struct ContributionPassInputs<'a> {
    pub(crate) state: &'a RunnerState,
    pub(crate) considered: &'a Considered,
    pub(crate) repository: &'a str,
    pub(crate) pulls: &'a PullObservation,
    pub(crate) port: &'a dyn ContributionGitHub,
    pub(crate) read_token: Option<&'a str>,
    pub(crate) now: Timestamp,
}

/// Executes outside-contribution classification and checkout-free isolated
/// comparison over the shared `PullObservation`, updating `contribution_observations`
/// and `read_heads` (`ReadSubjectKind::Contribution`) and leaving unresolved or
/// incomplete pull requests owed.
pub(crate) fn pass(
    inputs: &ContributionPassInputs<'_>,
    prepared: PreparedContributions,
    trigger: &mut RoundTrigger<'_>,
) -> ContributionPassResult {
    let ContributionPassInputs {
        state,
        considered,
        repository,
        pulls,
        port,
        read_token,
        now,
    } = *inputs;
    let project = &considered.project.slug;
    let Some(bar) = prepared.bar else {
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
        trusted_bots: &[],
    };

    let mut active_outside: BTreeMap<u64, OutsidePullCandidate> = BTreeMap::new();
    let mut result = ContributionPassResult {
        completed: true,
        ..Default::default()
    };

    for pull in &pulls.pulls {
        match classify_pull(&pull.raw, repository, &bar, &ctx) {
            ContributionPullClass::Outside(candidate) => {
                active_outside.insert(candidate.number, candidate);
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
                result.unresolved_pulls.push((number, reason));
                result.completed = false;
            }
            ContributionPullClass::Draft => {}
            ContributionPullClass::Settled { .. } => {
                // Terminal sources remain excluded and create no new obligation
                // from post-adoption pushes alone.
            }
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
    // set (closed, merged, draft, settled, or moved into todo/trusted ownership).
    for stale_pr in prepared.persisted.keys() {
        if !active_outside.contains_key(stale_pr) {
            if let Err(error) =
                delete_contribution_observation(state, project, repository, *stale_pr)
            {
                tracing::warn!(
                    event = "contribution_observation_prune_failed",
                    project = %project,
                    pull = stale_pr,
                    error = %error
                );
                result.completed = false;
            }
            trigger.owed.contribution_pulls.remove(stale_pr);
        }
    }
    let live_keys: BTreeSet<String> = active_outside.keys().map(u64::to_string).collect();
    if let Ok(read_heads) = load_read_heads(state, project)
        && read_heads_need_prune(&read_heads, ReadSubjectKind::Contribution, &live_keys)
        && let Err(error) =
            prune_read_heads(state, project, ReadSubjectKind::Contribution, &live_keys)
    {
        tracing::warn!(
            event = "contribution_read_heads_prune_failed",
            project = %project,
            error = %error
        );
    }

    if active_outside.is_empty() {
        trigger.owed.contribution_pulls.clear();
        return result;
    }

    let remote_url = match comparison_remote_url(&considered.project.root, repository) {
        Ok(url) => url,
        Err(error) => {
            tracing::warn!(
                event = "contribution_remote_unresolved",
                project = %project,
                error = %error
            );
            trigger
                .owed
                .contribution_pulls
                .extend(active_outside.keys().copied());
            result
                .incomplete_pulls
                .extend(active_outside.keys().copied());
            result.completed = false;
            return result;
        }
    };

    let mut head_records: Vec<(String, CommitSha)> = Vec::new();
    for (pull_number, candidate) in active_outside {
        let existing = prepared.persisted.get(&pull_number);
        let explicitly_owed = trigger.owed.contribution_pulls.contains(&pull_number);
        if !explicitly_owed
            && observation_matches_candidate(existing, repository, &candidate, &bar)
            && let Some(record) = existing
        {
            result.unchanged.push(record.clone());
            continue;
        }

        match compare_candidate(
            &remote_url,
            repository,
            candidate,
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
                    // Preserve check_run_id on the same head so Task 7 updates
                    // the existing check run rather than creating duplicates.
                    check_run_id: if same_head {
                        existing.and_then(|prev| prev.check_run_id)
                    } else {
                        None
                    },
                    // Preserve confirmed offer coordinates only when the full
                    // comparison digest is unchanged; any fresh digest
                    // invalidates earlier offers.
                    offer_id: if same_digest {
                        existing.and_then(|prev| prev.offer_id.clone())
                    } else {
                        None
                    },
                    offer_comment_id: if same_digest {
                        existing.and_then(|prev| prev.offer_comment_id)
                    } else {
                        None
                    },
                    offer_comment_key: if same_digest {
                        existing.and_then(|prev| prev.offer_comment_key.clone())
                    } else {
                        None
                    },
                    offer_comment_url: if same_digest {
                        existing.and_then(|prev| prev.offer_comment_url.clone())
                    } else {
                        None
                    },
                    offer_published_at: if same_digest {
                        existing.and_then(|prev| prev.offer_published_at)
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
                    result.incomplete_pulls.insert(pull_number);
                    result.completed = false;
                    continue;
                }
                head_records.push((pull_number.to_string(), compared.comparison.head.clone()));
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
                result.incomplete_pulls.insert(pull_number);
                result.completed = false;
            }
        }
    }

    if !head_records.is_empty() {
        let refs: Vec<(ReadSubjectKind, &str, &CommitSha)> = head_records
            .iter()
            .map(|(key, sha)| (ReadSubjectKind::Contribution, key.as_str(), sha))
            .collect();
        if let Err(error) = record_read_heads(state, project, &refs, now) {
            tracing::warn!(
                event = "contribution_read_heads_record_failed",
                project = %project,
                error = %error
            );
        }
    }

    result
}
