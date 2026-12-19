//! The pull-request listing of an opted-in project, read page by page under
//! conditional validators kept in Runner-owned `request_validators` in
//! `state/instrukt.db` (`pull-request-review`, Observation).

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::ids::ProjectSlug;
use serde_json::Value;

use crate::ci::{CiError, Fetched, conditional_get};
use crate::state::RunnerState;
use crate::validators::{CachedValidator, RequestValidators};

/// The listing's page size; a shorter page ends it.
const PAGE_SIZE: usize = 100;

/// Key prefix for pull-request listing pages in `request_validators`.
const PULLS_PREFIX: &str = "review:pulls:page:";

fn page_key(page: usize) -> String {
    format!("{PULLS_PREFIX}{page}")
}

/// Loads the last observed open pull-request listing pages directly from
/// `request_validators` (`review:pulls:page:*`) without making any GitHub
/// request (`pull-request-review`, Observation).
pub(crate) fn load_cached_open_pulls(
    state: &RunnerState,
    project: &ProjectSlug,
) -> Result<Vec<Value>, CiError> {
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
        pulls.extend(items);
    }
    Ok(pulls)
}

pub(crate) struct OpenPullsRequest<'a> {
    pub(crate) state: &'a RunnerState,
    pub(crate) project: &'a ProjectSlug,
    pub(crate) api_url: &'a str,
    pub(crate) repository: &'a str,
    pub(crate) token: &'a str,
    pub(crate) gate: &'a instrukt_outside::Gate,
    pub(crate) meter: &'a instrukt_outside::CallMeter,
}

/// Every open pull request of `repository`, oldest first, read page by
/// page until a short page ends the listing. `interval` takes any poll
/// interval GitHub sent.
///
/// Loads cached validators lock-free before HTTP, performs all conditional
/// GitHub reads outside any database transaction, and saves updated entries
/// while pruning stale trailing pages in one short WAL transaction afterwards.
pub(crate) fn open_pulls(
    req: &OpenPullsRequest<'_>,
    interval: &mut Option<i64>,
) -> Result<Vec<Value>, CiError> {
    let OpenPullsRequest {
        state,
        project,
        api_url,
        repository,
        token,
        gate,
        meter,
    } = *req;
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
        let cached = cached_pages.get(&key);
        let body = match conditional_get(
            &url,
            token,
            cached,
            gate,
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
        pulls.extend(items);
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

    Ok(pulls)
}
