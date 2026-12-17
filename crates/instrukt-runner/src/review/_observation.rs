//! The pull-request listing of an opted-in project, read page by page under
//! conditional validators kept in Runner-owned `request_validators` in
//! `state/instrukt.db` (`pull-request-review`, Observation).

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::ids::{CommitSha, ProjectSlug};
use jiff::Timestamp;
use serde_json::Value;

use crate::ci::{Cached, CiError, Fetched, conditional_get};
use crate::state::RunnerState;
use crate::validators::{CachedValidator, RequestValidators};

/// The listing's page size; a shorter page ends it.
const PAGE_SIZE: usize = 100;

/// Key prefix for pull-request listing pages in `request_validators`.
const PULLS_PREFIX: &str = "review:pulls:page:";

fn page_key(page: usize) -> String {
    format!("{PULLS_PREFIX}{page}")
}

/// One open pull request observed from GitHub's listing, carrying its parsed
/// per-pull identity alongside the raw listing entry for downstream consumers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ObservedPull {
    pub number: Option<u64>,
    pub draft: bool,
    pub head_sha: Option<CommitSha>,
    pub base_sha: Option<CommitSha>,
    pub head_branch: Option<String>,
    pub base_branch: Option<String>,
    pub head_repo: Option<String>,
    pub author_association: Option<String>,
    pub raw: Value,
}

impl ObservedPull {
    pub(crate) fn from_value(raw: Value) -> Self {
        let number = raw["number"].as_u64();
        let draft = raw["draft"] == Value::Bool(true);
        let head_sha = raw["head"]["sha"]
            .as_str()
            .and_then(|sha| CommitSha::parse(sha).ok());
        let base_sha = raw["base"]["sha"]
            .as_str()
            .and_then(|sha| CommitSha::parse(sha).ok());
        let head_branch = raw["head"]["ref"].as_str().map(str::to_owned);
        let base_branch = raw["base"]["ref"].as_str().map(str::to_owned);
        let head_repo = raw["head"]["repo"]["full_name"].as_str().map(str::to_owned);
        let author_association = raw["author_association"].as_str().map(str::to_owned);
        Self {
            number,
            draft,
            head_sha,
            base_sha,
            head_branch,
            base_branch,
            head_repo,
            author_association,
            raw,
        }
    }
}

/// Complete open pull-request listing for one project pass, sourced from
/// either a live conditional read or cached listing pages.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PullObservation {
    pub pulls: Vec<ObservedPull>,
}

/// Parameters for observing a project's open pull requests once in a pass.
pub(crate) struct ObservationRequest<'a> {
    pub state: &'a RunnerState,
    pub project: &'a ProjectSlug,
    pub api_url: &'a str,
    pub repository: &'a str,
    pub token: &'a str,
    pub now: Timestamp,
    pub meter: &'a instrukt_outside::CallMeter,
    pub credentials: Option<&'a dyn crate::interfaces::GitHubCredentials>,
}

/// Loads the last observed open pull-request listing pages directly from
/// `request_validators` (`review:pulls:page:*`) without making any GitHub
/// request (`pull-request-review`, Observation).
pub(crate) fn load_cached(
    state: &RunnerState,
    project: &ProjectSlug,
) -> Result<PullObservation, CiError> {
    let validators = RequestValidators::new(state.clone());
    let cached_pages = validators
        .load_prefix(project, PULLS_PREFIX)
        .map_err(|error| CiError::Body {
            url: state.home().state_db_file().display().to_string(),
            message: error.to_string(),
        })?;
    let mut numbered: Vec<(usize, &str)> = cached_pages
        .iter()
        .filter_map(|(key, entry)| {
            let page = key.strip_prefix(PULLS_PREFIX)?.parse::<usize>().ok()?;
            Some((page, entry.body.as_str()))
        })
        .collect();
    numbered.sort_unstable_by_key(|(page, _)| *page);
    let mut pulls = Vec::new();
    for (page, body) in numbered {
        let items: Vec<Value> = serde_json::from_str(body).map_err(|error| CiError::Body {
            url: page_key(page),
            message: error.to_string(),
        })?;
        pulls.extend(items.into_iter().map(ObservedPull::from_value));
    }
    Ok(PullObservation { pulls })
}

/// Whether the current round needs a live conditional pull-request listing
/// rather than reusing cached listing pages.
pub(crate) fn needs_live_listing(
    trigger: &crate::runner::RoundTrigger<'_>,
    force_live: bool,
) -> bool {
    trigger.sweep
        || !trigger.notices.pull_requests.is_empty()
        || force_live
        || trigger.owed.review_listing
}

/// Observes a project's open pull requests once for the current pass: performs
/// a complete conditional listing when triggered, or recovers cached pages
/// without GitHub HTTP otherwise.
pub(crate) fn observe(
    request: &ObservationRequest<'_>,
    cached: Option<PullObservation>,
    force_live: bool,
    trigger: &mut crate::runner::RoundTrigger<'_>,
) -> Result<PullObservation, String> {
    if needs_live_listing(trigger, force_live) {
        let mut interval = None;
        let listed = open_pulls(
            request.state,
            request.project,
            request.api_url,
            request.repository,
            request.token,
            &mut interval,
            request.meter,
        );
        if let Some(seconds) = interval
            && let Err(error) =
                crate::ci::defer_polling(request.state, request.project, seconds, request.now)
        {
            tracing::warn!(event = "ci_observation_state_failed", error = %error);
        }
        match listed {
            Ok(pulls) => {
                trigger.owed.review_listing = false;
                Ok(pulls)
            }
            Err(error) => {
                if let Some(credentials) = request.credentials {
                    match error {
                        CiError::Status { status, .. } => {
                            credentials.observe_http_status(
                                request.repository,
                                instrukt_core::github::Operation::ReviewObserve,
                                status,
                                false,
                            );
                        }
                        CiError::RateLimited { status, .. } => {
                            credentials.observe_http_status(
                                request.repository,
                                instrukt_core::github::Operation::ReviewObserve,
                                status,
                                true,
                            );
                        }
                        _ => {}
                    }
                }
                trigger.owed.review_listing = true;
                Err(error.to_string())
            }
        }
    } else if let Some(cached) = cached {
        Ok(cached)
    } else {
        load_cached(request.state, request.project).map_err(|error| error.to_string())
    }
}

/// Every open pull request of `repository`, oldest first, read page by
/// page until a short page ends the listing. `interval` takes any poll
/// interval GitHub sent.
///
/// Loads cached validators lock-free before HTTP, performs all conditional
/// GitHub reads outside any database transaction, and saves updated entries
/// while pruning stale trailing pages in one short WAL transaction afterwards.
fn open_pulls(
    state: &RunnerState,
    project: &ProjectSlug,
    api_url: &str,
    repository: &str,
    token: &str,
    interval: &mut Option<i64>,
    meter: &instrukt_outside::CallMeter,
) -> Result<PullObservation, CiError> {
    let validators = RequestValidators::new(state.clone());
    let cached_pages = validators
        .load_prefix(project, PULLS_PREFIX)
        .map_err(|error| CiError::Body {
            url: state.home().state_db_file().display().to_string(),
            message: error.to_string(),
        })?;

    let mut pulls = Vec::new();
    let mut updates: BTreeMap<String, Option<CachedValidator>> = BTreeMap::new();
    let mut keep_keys = BTreeSet::new();
    let mut last_page = 0usize;

    for page in 1.. {
        let key = page_key(page);
        let url = format!(
            "{}/repos/{repository}/pulls?state=open&sort=created&direction=asc&per_page={PAGE_SIZE}&page={page}",
            api_url.trim_end_matches('/')
        );
        let cached = cached_pages.get(&key).map(|entry| Cached {
            etag: entry.etag.clone(),
            body: entry.body.clone(),
        });
        let body = match conditional_get(
            &url,
            token,
            cached.as_ref(),
            interval,
            Some(meter),
            "runner.review.observe",
        )? {
            Fetched::Unchanged { body } => body,
            Fetched::Fresh { etag, body } => {
                updates.insert(
                    key.clone(),
                    etag.map(|etag| CachedValidator {
                        etag,
                        body: body.clone(),
                    }),
                );
                body
            }
        };
        keep_keys.insert(key);
        let items: Vec<Value> = serde_json::from_str(&body).map_err(|error| CiError::Body {
            url: url.clone(),
            message: error.to_string(),
        })?;
        let full = items.len() == PAGE_SIZE;
        pulls.extend(items.into_iter().map(ObservedPull::from_value));
        last_page = page;
        if !full {
            break;
        }
    }

    let has_stale_pages = cached_pages
        .keys()
        .any(|existing| !keep_keys.contains(existing));
    if !updates.is_empty() || has_stale_pages {
        validators
            .save_and_prune_prefix(project, PULLS_PREFIX, &updates, &keep_keys)
            .map_err(|error| CiError::Body {
                url: state.home().state_db_file().display().to_string(),
                message: error.to_string(),
            })?;
        tracing::debug!(
            event = "review_pulls_validators_updated",
            project = %project,
            pages = last_page,
            updated = updates.len()
        );
    }

    Ok(PullObservation { pulls })
}
