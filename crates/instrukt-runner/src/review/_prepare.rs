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
    pub(super) observation: Option<_observation::PullObservation>,
    pub(super) classified: Option<_eligibility::ClassifiedObservation>,
    pub(super) identities: Option<crate::interfaces::ReviewIdentities>,
    pub(super) todo_pulls: Option<BTreeSet<u64>>,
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
            observation: None,
            classified: None,
            identities: None,
            todo_pulls: None,
        }
    }

    pub(crate) fn has_classified(&self) -> bool {
        self.classified.is_some()
    }

    pub(crate) fn take_cached_observation(&mut self) -> Option<_observation::PullObservation> {
        self.observation.take().or_else(|| {
            self.classified
                .take()
                .map(|classified| _observation::PullObservation {
                    pulls: classified.pulls.into_iter().map(|c| c.pull).collect(),
                })
        })
    }
}

pub(crate) fn classify_eligible_heads(
    project: &ProjectSlug,
    classified: &_eligibility::ClassifiedObservation,
) -> BTreeMap<CommitSha, Vec<_eligibility::Eligible>> {
    let mut heads: BTreeMap<CommitSha, Vec<_eligibility::Eligible>> = BTreeMap::new();
    for entry in &classified.pulls {
        match &entry.eligibility {
            Ok(eligible) => heads
                .entry(eligible.head.clone())
                .or_default()
                .push(eligible.clone()),
            Err(reason) => {
                tracing::debug!(event = "review_pull_ineligible", project = %project, pull = entry.pull.number, reason = ?reason);
            }
        }
    }
    heads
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

    let cached_observation = match _observation::load_cached(state, &project.slug) {
        Ok(observation) => observation,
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
                observation: Some(cached_observation),
                ..PreparedReview::from_parts(true, is_company_repo, proposal_plan)
            };
        }
    };
    let todo_pulls = match port.todo_pulls(&project.slug) {
        Ok(todo_pulls) => todo_pulls,
        Err(error) => {
            tracing::warn!(event = "review_todo_pulls_unreadable", project = %project.slug, error = %error);
            return PreparedReview {
                observation: Some(cached_observation),
                identities: Some(identities),
                ..PreparedReview::from_parts(true, is_company_repo, proposal_plan)
            };
        }
    };
    let classified =
        _eligibility::classify(cached_observation, repository, &identities, &todo_pulls);
    let heads = classify_eligible_heads(&project.slug, &classified);
    let eligible: Vec<(u64, CommitSha)> = heads
        .iter()
        .flat_map(|(head, at)| at.iter().map(move |pull| (pull.number, head.clone())))
        .collect();
    let publish_trigger = publish_trigger_from(trigger);
    let github_owed = match port.has_owed_publications(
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
    PreparedReview {
        github_owed,
        is_company_repo,
        proposal_plan,
        observation: None,
        classified: Some(classified),
        identities: Some(identities),
        todo_pulls: Some(todo_pulls),
    }
}
