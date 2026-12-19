//! Pure local review preparation built once before `port.readiness` and
//! consumed by `review::pass` so proposal fetching, cached PR loading, and
//! eligibility classification never run twice on one round.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::ids::{CommitSha, ProjectSlug};

use super::{_eligibility, _observation, _proposals};
use crate::state::RunnerState;

pub(crate) struct PreparedReview {
    pub(crate) github_owed: bool,
    pub(super) is_company_repo: bool,
    pub(super) proposal_plan: Option<Result<_proposals::ProposalPlan, String>>,
    pub(super) cached_pulls: Option<Vec<serde_json::Value>>,
    pub(super) identities: Option<crate::interfaces::ReviewIdentities>,
    pub(super) todo_pulls: Option<BTreeSet<u64>>,
    pub(super) adopted_pulls: Option<BTreeSet<u64>>,
}

impl PreparedReview {
    fn from_parts(
        github_owed: bool,
        is_company_repo: bool,
        proposal_plan: Option<Result<_proposals::ProposalPlan, String>>,
    ) -> Self {
        Self {
            github_owed,
            is_company_repo,
            proposal_plan,
            cached_pulls: None,
            identities: None,
            todo_pulls: None,
            adopted_pulls: None,
        }
    }
}

pub(crate) fn partition_pulls(
    project: &ProjectSlug,
    pulls: &[serde_json::Value],
    repository: &str,
    identities: &crate::interfaces::ReviewIdentities,
    todo_pulls: &BTreeSet<u64>,
    adopted_pulls: &BTreeSet<u64>,
) -> (
    BTreeMap<CommitSha, Vec<_eligibility::Eligible>>,
    Vec<crate::interfaces::IntakePull>,
) {
    let mut heads: BTreeMap<CommitSha, Vec<_eligibility::Eligible>> = BTreeMap::new();
    let mut outside = Vec::new();
    for pull in pulls {
        match _eligibility::classify(pull, repository, identities, todo_pulls, adopted_pulls) {
            _eligibility::PullPartition::Trusted(eligible) => heads
                .entry(eligible.head.clone())
                .or_default()
                .push(eligible),
            _eligibility::PullPartition::Outside(ext) => {
                outside.push(crate::interfaces::IntakePull {
                    number: ext.number,
                    head: ext.head,
                });
            }
            _eligibility::PullPartition::Excluded(reason) => {
                tracing::debug!(event = "review_pull_ineligible", project = %project, pull = pull["number"].as_u64(), reason = ?reason);
            }
        }
    }
    (heads, outside)
}

pub(crate) fn publish_trigger_from(
    trigger: &crate::runner::RoundTrigger<'_>,
) -> crate::interfaces::PublishTrigger {
    let mut notice_pulls = trigger.notices.pull_requests.clone();
    notice_pulls.extend(trigger.notices.review_pulls.iter().copied());
    crate::interfaces::PublishTrigger {
        sweep: trigger.sweep,
        notice_commits: trigger.notices.commits.clone(),
        notice_pulls,
    }
}

/// Pure local preparation (zero GitHub calls, zero credentials): computes the
/// proposal plan (at most one `git fetch --prune`), loads cached open pulls,
/// classifies eligible heads, and asks `port.has_owed_publications` once.
pub(crate) fn prepare(
    cx: &crate::runner::RunnerContext<'_>,
    state: &RunnerState,
    considered: &crate::runner::Considered,
    candidate: Option<&CommitSha>,
    repository: &str,
    trigger: &crate::runner::RoundTrigger<'_>,
) -> PreparedReview {
    let project = &considered.project;
    let is_company_repo = cx.wiring.company.is_some()
        && instrukt_core::publication::is_company_repository(&project.root).unwrap_or_else(
            |error| {
                tracing::warn!(event = "proposal_home_unknown", project = %project.slug, error = %error);
                false
            },
        );
    let proposal_plan = if is_company_repo {
        cx.wiring
            .company
            .as_deref()
            .map(|company| _proposals::plan(cx.home, state, project, company, trigger))
    } else {
        None
    };
    let proposal_github_owed = proposal_plan.as_ref().is_some_and(|plan| match plan {
        Ok(plan) => plan.has_github_work(),
        Err(error) => {
            tracing::warn!(event = "proposal_plan_failed", project = %project.slug, error = %error);
            false
        }
    });
    let trigger_owed = trigger.sweep
        || !trigger.notices.pull_requests.is_empty()
        || !trigger.notices.review_pulls.is_empty()
        || !trigger.notices.issues.is_empty()
        || trigger.owed.review_listing
        || !trigger.owed.coreview_pulls.is_empty()
        || trigger.owed.proposals
        || proposal_github_owed;

    let Some(port) = &cx.wiring.review else {
        return PreparedReview::from_parts(false, is_company_repo, proposal_plan);
    };
    if trigger_owed {
        return PreparedReview::from_parts(true, is_company_repo, proposal_plan);
    }

    let cached_pulls = match _observation::load_cached_open_pulls(state, &project.slug) {
        Ok(pulls) => pulls,
        Err(error) => {
            tracing::warn!(event = "review_cached_pulls_unreadable", project = %project.slug, error = %error);
            return PreparedReview::from_parts(true, is_company_repo, proposal_plan);
        }
    };
    let identities = match port.identities() {
        Ok(identities) => identities,
        Err(error) => {
            tracing::warn!(event = "review_identities_unreadable", project = %project.slug, error = %error);
            return PreparedReview {
                cached_pulls: Some(cached_pulls),
                ..PreparedReview::from_parts(true, is_company_repo, proposal_plan)
            };
        }
    };
    let todo_pulls = match port.todo_pulls(&project.slug) {
        Ok(todo_pulls) => todo_pulls,
        Err(error) => {
            tracing::warn!(event = "review_todo_pulls_unreadable", project = %project.slug, error = %error);
            return PreparedReview {
                cached_pulls: Some(cached_pulls),
                identities: Some(identities),
                ..PreparedReview::from_parts(true, is_company_repo, proposal_plan)
            };
        }
    };
    let adopted_pulls = match port.adopted_pulls(&project.slug) {
        Ok(adopted) => adopted,
        Err(error) => {
            tracing::warn!(event = "review_adopted_pulls_unreadable", project = %project.slug, error = %error);
            BTreeSet::new()
        }
    };
    let (heads, _) = partition_pulls(
        &project.slug,
        &cached_pulls,
        repository,
        &identities,
        &todo_pulls,
        &adopted_pulls,
    );
    let eligible: Vec<(u64, CommitSha)> = heads
        .iter()
        .flat_map(|(head, at)| at.iter().map(move |pull| (pull.number, head.clone())))
        .collect();
    let publish_trigger = publish_trigger_from(trigger);
    let review_pub_owed = match port.has_owed_publications(
        project,
        &eligible,
        candidate,
        &publish_trigger,
    ) {
        Ok(owed) => owed,
        Err(error) => {
            tracing::warn!(event = "review_owed_publications_unreadable", project = %project.slug, error = %error);
            true
        }
    };
    let intake_enabled = considered
        .config
        .review_contributor_intake()
        .unwrap_or(false);
    let intake_owed = intake_enabled
        && match port.has_owed_intake(&project.slug) {
            Ok(owed) => owed,
            Err(error) => {
                tracing::warn!(event = "review_owed_intake_unreadable", project = %project.slug, error = %error);
                true
            }
        };
    PreparedReview {
        github_owed: review_pub_owed || intake_owed,
        is_company_repo,
        proposal_plan,
        cached_pulls: Some(cached_pulls),
        identities: Some(identities),
        todo_pulls: Some(todo_pulls),
        adopted_pulls: Some(adopted_pulls),
    }
}
