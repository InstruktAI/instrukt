//! Canonical-branch required-check acquisition, reporter resolution, and
//! matching (`integration-gate`, "Candidate and verification";
//! `event-activation`, "Sources and reactions").
//!
//! Reads both of GitHub's applicable views for the canonical branch — classic
//! branch protection (`GET /repos/{owner}/{repo}/branches/{branch}`) and
//! active branch rules (`GET /repos/{owner}/{repo}/rules/branches/{branch}`)
//! — through one shared live/cache walker, and verifies source-pinned status
//! creators via `GET /apps/{slug}` only when no matching check run satisfies
//! the pin. Missing, opaque, or malformed responses fail closed as unavailable
//! rather than synthesizing empty requirements.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::ids::{CommitSha, ProjectSlug};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;

use super::{
    CachedCheckFilter, CheckRun, CheckRuns, CiClient, CiError, CiState, CombinedStatus,
    CommitChecks, CommitEvidence, ContributionBarIdentity, StatusRoute, Validators,
    load_validators, parse, walk_commit_checks,
};
use crate::state::RunnerState;

/// The selected reviewer App identity: its bot actor (for status creator
/// separation) and numeric GitHub App ID (for source-pinned `instrukt/review`
/// delegation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewerIdentity {
    pub bot: instrukt_core::github::Bot,
    pub app_id: u64,
}

/// Whether the canonical branch's required CI checks were established and
/// satisfied on the active candidate commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateRequirements {
    /// Canonical requirements were established and empty after eligible
    /// automatic-review delegation; `no_ci` remains permitted when the
    /// canonical head also reports nothing.
    NoneRequired,
    /// Canonical requirements were established, non-empty, and every required
    /// check is satisfied on this exact candidate.
    Satisfied,
    /// Canonical requirements were established, and at least one required
    /// check is missing, skipped, or from a non-matching source.
    Unsatisfied,
    /// Canonical requirements or a needed status-reporter App could not be
    /// established (inaccessible, malformed, or cache-incomplete).
    Unavailable,
}

/// Cached candidate commit evidence alongside its evaluated requirement
/// standing from the same `request_validators` snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateChecks {
    pub checks: CommitChecks,
    pub requirements: CandidateRequirements,
}

/// Page size for active branch rules; a shorter page ends pagination.
const RULES_PAGE: usize = 100;

/// RFC 3986 unreserved characters left unencoded inside one URL path segment.
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn encode_segment(segment: &str) -> String {
    utf8_percent_encode(segment, PATH_SEGMENT).to_string()
}

/// One required CI context on the canonical branch, with its optional positive
/// GitHub App ID constraint.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct RequiredCheck {
    pub(crate) context: String,
    pub(crate) app_id: Option<u64>,
}

pub(crate) fn branch_url(api_url: &str, repository: &str, branch: &str) -> String {
    format!(
        "{}/repos/{repository}/branches/{}",
        api_url.trim_end_matches('/'),
        encode_segment(branch),
    )
}

pub(crate) fn rules_page_url(api_url: &str, repository: &str, branch: &str, page: usize) -> String {
    format!(
        "{}/repos/{repository}/rules/branches/{}?per_page={RULES_PAGE}&page={page}",
        api_url.trim_end_matches('/'),
        encode_segment(branch),
    )
}

pub(crate) fn app_url(api_url: &str, slug: &str) -> String {
    format!(
        "{}/apps/{}",
        api_url.trim_end_matches('/'),
        encode_segment(slug),
    )
}

#[derive(Debug, Deserialize)]
struct GitHubAppRecord {
    id: u64,
    slug: String,
}

fn parse_bot_slug(creator: Option<&serde_json::Value>) -> Option<&str> {
    let creator = creator?;
    if creator.get("type").and_then(serde_json::Value::as_str) != Some("Bot") {
        return None;
    }
    let login = creator.get("login").and_then(serde_json::Value::as_str)?;
    let slug = login.strip_suffix("[bot]")?;
    let valid = !slug.is_empty() && slug.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    valid.then_some(slug)
}

fn parse_app_record(url: &str, expected_slug: &str, body: &str) -> Result<u64, CiError> {
    let record: GitHubAppRecord = parse(url, body)?;
    if record.id == 0 || !record.slug.eq_ignore_ascii_case(expected_slug) {
        return Err(body_error(
            url,
            "GitHub App identity does not match requested bot slug",
        ));
    }
    Ok(record.id)
}

fn is_delegated_review(req: &RequiredCheck, reviewer: Option<&ReviewerIdentity>) -> bool {
    let Some(reviewer) = reviewer else {
        return false;
    };
    req.context
        .eq_ignore_ascii_case(super::REVIEW_STATUS_CONTEXT)
        && req.app_id.is_none_or(|pin| pin == reviewer.app_id)
}

fn is_delegated_contribution_bar(
    req: &RequiredCheck,
    bar: Option<ContributionBarIdentity>,
) -> bool {
    let Some(bar) = bar else {
        return false;
    };
    req.context == crate::contributions::CONTRIBUTION_BAR_CHECK_NAME
        && req.app_id == Some(bar.app_id)
}

enum AppResolution {
    Resolved(u64),
    CacheMiss,
}

/// Evaluates coalesced canonical-branch requirements against observed commit
/// evidence on one exact candidate SHA. Calls `resolve_app` only when raw
/// checks are green, no other requirement is already unmet, and a pinned
/// requirement lacks a matching check run but has a successful Bot-created
/// status; deduplicates lookups by case-insensitive slug within the call.
fn evaluate_requirements(
    requirements: &[RequiredCheck],
    status: &CombinedStatus,
    runs: &CheckRuns,
    raw_state: CiState,
    filter: CachedCheckFilter<'_>,
    mut resolve_app: impl FnMut(&str) -> Result<AppResolution, CiError>,
) -> Result<CandidateRequirements, CiError> {
    let effective: Vec<&RequiredCheck> = requirements
        .iter()
        .filter(|req| {
            !is_delegated_review(req, filter.reviewer)
                && !is_delegated_contribution_bar(req, filter.contribution_bar)
        })
        .collect();
    if effective.is_empty() {
        return Ok(CandidateRequirements::NoneRequired);
    }
    if raw_state != CiState::Green {
        return Ok(CandidateRequirements::Unsatisfied);
    }

    // Keep only the latest check run per `(name, app_id)` so an older success
    // cannot override a newer skipped/non-attesting report.
    let mut latest_runs: BTreeMap<(&str, Option<u64>), (u64, usize, &CheckRun)> = BTreeMap::new();
    for (idx, run) in runs.check_runs.iter().enumerate() {
        let key = (run.name.as_str(), run.app_id());
        let replace = latest_runs
            .get(&key)
            .is_none_or(|(prev_id, prev_idx, _)| (run.id, idx) >= (*prev_id, *prev_idx));
        if replace {
            latest_runs.insert(key, (run.id, idx, run));
        }
    }

    let mut needed_pins: Vec<(&str, u64)> = Vec::new();
    for req in &effective {
        let satisfied_by_run = match req.app_id {
            Some(pin) => latest_runs
                .get(&(req.context.as_str(), Some(pin)))
                .is_some_and(|(_, _, run)| run.attests_execution()),
            None => latest_runs
                .iter()
                .any(|((name, _), (_, _, run))| *name == req.context && run.attests_execution()),
        };
        if satisfied_by_run {
            continue;
        }
        let matching_status = status.statuses.iter().find(|entry| {
            entry
                .context
                .as_deref()
                .is_some_and(|ctx| ctx.eq_ignore_ascii_case(&req.context))
        });
        let Some(entry) = matching_status.filter(|entry| entry.state == "success") else {
            return Ok(CandidateRequirements::Unsatisfied);
        };
        if let Some(pin) = req.app_id {
            let Some(slug) = parse_bot_slug(entry.creator.as_ref()) else {
                return Ok(CandidateRequirements::Unsatisfied);
            };
            needed_pins.push((slug, pin));
        }
    }

    let mut resolved: BTreeMap<String, Option<u64>> = BTreeMap::new();
    let mut cache_miss = false;
    for (slug, pin) in needed_pins {
        let key = slug.to_ascii_lowercase();
        let app_id = if let Some(&known) = resolved.get(&key) {
            known
        } else {
            let fetched = match resolve_app(slug)? {
                AppResolution::Resolved(id) => Some(id),
                AppResolution::CacheMiss => None,
            };
            resolved.insert(key, fetched);
            fetched
        };
        match app_id {
            Some(id) if id == pin => {}
            Some(_) => return Ok(CandidateRequirements::Unsatisfied),
            None => cache_miss = true,
        }
    }
    if cache_miss {
        Ok(CandidateRequirements::Unavailable)
    } else {
        Ok(CandidateRequirements::Satisfied)
    }
}

#[derive(Debug, Deserialize)]
struct BranchResponse {
    protected: Option<bool>,
    protection: Option<BranchProtection>,
}

#[derive(Debug, Deserialize)]
struct BranchProtection {
    enabled: Option<bool>,
    required_status_checks: Option<RequiredStatusChecks>,
}

#[derive(Debug, Deserialize)]
struct RequiredStatusChecks {
    enforcement_level: Option<String>,
    contexts: Option<Vec<String>>,
    checks: Option<Vec<RequiredStatusCheckEntry>>,
}

#[derive(Debug, Deserialize)]
struct RequiredStatusCheckEntry {
    context: String,
    #[serde(default)]
    app_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct BranchRule {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    parameters: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct RequiredStatusChecksRuleParams {
    required_status_checks: Option<Vec<RuleRequiredCheckEntry>>,
}

#[derive(Debug, Deserialize)]
struct RuleRequiredCheckEntry {
    context: String,
    #[serde(default)]
    integration_id: Option<i64>,
}

fn body_error(url: &str, message: impl Into<String>) -> CiError {
    CiError::Body {
        url: url.to_owned(),
        message: message.into(),
    }
}

fn positive_app_id(raw: Option<i64>) -> Option<u64> {
    raw.filter(|&id| id > 0).map(|id| id as u64)
}

fn parse_branch_requirements(url: &str, body: &str) -> Result<Vec<RequiredCheck>, CiError> {
    let branch: BranchResponse = parse(url, body)?;
    let Some(protected) = branch.protected else {
        return Err(body_error(url, "branch response omits protected status"));
    };
    if !protected {
        if branch
            .protection
            .as_ref()
            .and_then(|p| p.enabled)
            .unwrap_or(false)
        {
            return Err(body_error(
                url,
                "unprotected branch reports enabled protection",
            ));
        }
        return Ok(Vec::new());
    }
    let Some(protection) = branch.protection else {
        return Err(body_error(
            url,
            "protected branch response omits protection details",
        ));
    };
    match protection.enabled {
        Some(false) => Ok(Vec::new()),
        None => Err(body_error(
            url,
            "protected branch response omits protection.enabled",
        )),
        Some(true) => {
            let Some(rsc) = protection.required_status_checks else {
                return Err(body_error(
                    url,
                    "enabled branch protection omits required_status_checks",
                ));
            };
            let contexts_empty = rsc.contexts.as_deref().is_none_or(<[_]>::is_empty);
            let checks_empty = rsc.checks.as_deref().is_none_or(<[_]>::is_empty);
            if rsc.enforcement_level.as_deref() == Some("off") && contexts_empty && checks_empty {
                return Ok(Vec::new());
            }
            if rsc.contexts.is_none() && rsc.checks.is_none() {
                return Err(body_error(
                    url,
                    "required_status_checks omits both contexts and checks",
                ));
            }
            let mut required = Vec::new();
            for context in rsc.contexts.unwrap_or_default() {
                if context.trim().is_empty() {
                    return Err(body_error(
                        url,
                        "required_status_checks context must be nonempty",
                    ));
                }
                required.push(RequiredCheck {
                    context,
                    app_id: None,
                });
            }
            for entry in rsc.checks.unwrap_or_default() {
                if entry.context.trim().is_empty() {
                    return Err(body_error(
                        url,
                        "required_status_checks check context must be nonempty",
                    ));
                }
                required.push(RequiredCheck {
                    context: entry.context,
                    app_id: positive_app_id(entry.app_id),
                });
            }
            Ok(required)
        }
    }
}

fn parse_rules_page(url: &str, body: &str) -> Result<(usize, Vec<RequiredCheck>), CiError> {
    let rules: Vec<BranchRule> = parse(url, body)?;
    let count = rules.len();
    let mut required = Vec::new();
    for rule in rules {
        if rule.kind != "required_status_checks" {
            continue;
        }
        let Some(raw_params) = rule.parameters else {
            return Err(body_error(
                url,
                "required_status_checks rule omits parameters",
            ));
        };
        let params: RequiredStatusChecksRuleParams =
            serde_json::from_value(raw_params).map_err(|err| body_error(url, err.to_string()))?;
        let Some(checks) = params.required_status_checks else {
            return Err(body_error(
                url,
                "required_status_checks rule omits required_status_checks list",
            ));
        };
        for entry in checks {
            if entry.context.trim().is_empty() {
                return Err(body_error(
                    url,
                    "required_status_checks rule context must be nonempty",
                ));
            }
            required.push(RequiredCheck {
                context: entry.context,
                app_id: positive_app_id(entry.integration_id),
            });
        }
    }
    Ok((count, required))
}

/// Deduplicates identical `(context, app_id)` pairs and drops redundant
/// unpinned entries whenever a pinned constraint exists for the same context,
/// retaining every distinct positive App ID pin.
pub(crate) fn coalesce_requirements(raw: Vec<RequiredCheck>) -> Vec<RequiredCheck> {
    let unique: BTreeSet<RequiredCheck> = raw.into_iter().collect();
    let pinned_contexts: BTreeSet<String> = unique
        .iter()
        .filter(|check| check.app_id.is_some())
        .map(|check| check.context.clone())
        .collect();
    unique
        .into_iter()
        .filter(|check| check.app_id.is_some() || !pinned_contexts.contains(check.context.as_str()))
        .collect()
}

/// Shared live/cache walker for canonical branch protection and all active
/// branch-rule pages. Returns `Ok(None)` when any required page is absent
/// from the local cache.
pub(crate) fn walk_branch_requirements(
    api_url: &str,
    repository: &str,
    branch: &str,
    mut fetch_page: impl FnMut(&str) -> Result<Option<String>, CiError>,
) -> Result<Option<(Vec<RequiredCheck>, usize)>, CiError> {
    let branch_req_url = branch_url(api_url, repository, branch);
    let Some(branch_body) = fetch_page(&branch_req_url)? else {
        return Ok(None);
    };
    let mut checks = parse_branch_requirements(&branch_req_url, &branch_body)?;
    let mut rules_pages = 0usize;
    for page in 1.. {
        let url = rules_page_url(api_url, repository, branch, page);
        let Some(body) = fetch_page(&url)? else {
            return Ok(None);
        };
        let (count, page_checks) = parse_rules_page(&url, &body)?;
        checks.extend(page_checks);
        rules_pages = page;
        if count < RULES_PAGE {
            break;
        }
    }
    Ok(Some((coalesce_requirements(checks), rules_pages)))
}

/// Live conditional read of the canonical branch's required checks. On any
/// incomplete or malformed refresh, invalidates the branch validator (and any
/// failed rules page) so offline reevaluation cannot resurrect an earlier
/// permissive policy.
pub(crate) fn read_live_branch_requirements(
    client: &CiClient<'_>,
    branch: &str,
    validators: &mut Validators,
    interval: &mut Option<i64>,
) -> Result<Vec<RequiredCheck>, CiError> {
    let branch_req_url = branch_url(&client.api_url, &client.repository, branch);
    let mut last_url = branch_req_url.clone();
    let result = walk_branch_requirements(&client.api_url, &client.repository, branch, |url| {
        last_url = url.to_owned();
        client.get(url, validators, interval).map(Some)
    });
    match result {
        Ok(Some((requirements, rules_pages))) => {
            let prefix = format!(
                "{}/repos/{}/rules/branches/{}?per_page={RULES_PAGE}&page=",
                client.api_url,
                client.repository,
                encode_segment(branch),
            );
            let stale: Vec<String> = validators
                .answers
                .keys()
                .filter(|key| {
                    key.strip_prefix(&prefix)
                        .and_then(|rest| rest.parse::<usize>().ok())
                        .is_some_and(|page| page > rules_pages)
                })
                .cloned()
                .collect();
            for key in stale {
                validators.invalidate(&key);
            }
            Ok(requirements)
        }
        Ok(None) => {
            validators.invalidate(&branch_req_url);
            Err(body_error(
                &branch_req_url,
                "live branch requirements read returned no page body",
            ))
        }
        Err(err) => {
            validators.invalidate(&branch_req_url);
            validators.invalidate(&last_url);
            Err(err)
        }
    }
}

/// Live conditional read and evaluation of the canonical branch's required
/// checks (and any needed Bot reporter Apps) for `evidence`. On any
/// incomplete or malformed policy/App refresh, invalidates the affected
/// validator entries so offline reevaluation cannot resurrect an earlier
/// permissive answer.
pub(crate) fn evaluate_live_candidate_requirements(
    client: &CiClient<'_>,
    branch: &str,
    evidence: &CommitEvidence,
    validators: &mut Validators,
    interval: &mut Option<i64>,
) -> Result<CandidateRequirements, CiError> {
    let requirements = read_live_branch_requirements(client, branch, validators, interval)?;
    evaluate_requirements(
        &requirements,
        &evidence.status,
        &evidence.runs,
        evidence.checks.state,
        CachedCheckFilter {
            reviewer: client.reviewer.as_ref(),
            contribution_bar: client.contribution_bar,
        },
        |slug| {
            let url = app_url(&client.api_url, slug);
            let parsed = client
                .get(&url, validators, interval)
                .and_then(|body| parse_app_record(&url, slug, &body));
            match parsed {
                Ok(id) => Ok(AppResolution::Resolved(id)),
                Err(err) => {
                    validators.invalidate(&url);
                    Err(err)
                }
            }
        },
    )
}

/// Lock-free read of the active candidate's cached CI evidence and canonical
/// branch requirement standing from `request_validators` (zero GitHub calls).
pub fn cached_candidate_checks(
    state: &RunnerState,
    project: &ProjectSlug,
    api_url: &str,
    repository: &str,
    commit: &CommitSha,
    canonical_branch: &str,
    reviewer: Option<&ReviewerIdentity>,
) -> Result<Option<CandidateChecks>, CiError> {
    cached_candidate_checks_filtered(
        state,
        project,
        api_url,
        repository,
        commit,
        canonical_branch,
        CachedCheckFilter {
            reviewer,
            contribution_bar: None,
        },
    )
}

/// Lock-free read of the active candidate's cached CI evidence and canonical
/// branch requirement standing with optional automatic-review and
/// verified project-App contribution-bar separation.
pub fn cached_candidate_checks_filtered(
    state: &RunnerState,
    project: &ProjectSlug,
    api_url: &str,
    repository: &str,
    commit: &CommitSha,
    canonical_branch: &str,
    filter: CachedCheckFilter<'_>,
) -> Result<Option<CandidateChecks>, CiError> {
    let validators = load_validators(state, project)?;
    let base = format!(
        "{}/repos/{repository}/commits/{commit}",
        api_url.trim_end_matches('/')
    );
    let reviewer_bot = filter.reviewer.map(|r| &r.bot);
    let Some(evidence) = walk_commit_checks(
        &base,
        StatusRoute::Listing,
        reviewer_bot,
        filter.contribution_bar,
        |url| Ok(validators.answers.get(url).map(|entry| entry.body.clone())),
    )?
    else {
        return Ok(None);
    };
    let resolve_requirements = || -> Result<CandidateRequirements, CiError> {
        let Some((reqs, _)) =
            walk_branch_requirements(api_url, repository, canonical_branch, |url| {
                Ok(validators.answers.get(url).map(|entry| entry.body.clone()))
            })?
        else {
            return Ok(CandidateRequirements::Unavailable);
        };
        evaluate_requirements(
            &reqs,
            &evidence.status,
            &evidence.runs,
            evidence.checks.state,
            filter,
            |slug| {
                let url = app_url(api_url, slug);
                let Some(entry) = validators.answers.get(&url) else {
                    return Ok(AppResolution::CacheMiss);
                };
                parse_app_record(&url, slug, &entry.body).map(AppResolution::Resolved)
            },
        )
    };
    let requirements = match resolve_requirements() {
        Ok(requirements) => requirements,
        Err(error) => {
            // Fail closed on positive completion while preserving raw commit
            // evidence (such as Red failures) for the caller.
            tracing::warn!(
                event = "ci_cached_requirements_unreadable",
                project = %project,
                commit = %commit,
                error = %error
            );
            CandidateRequirements::Unavailable
        }
    };
    Ok(Some(CandidateChecks {
        checks: evidence.checks,
        requirements,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_urls_encode_single_path_segments() {
        assert_eq!(
            branch_url("https://api.github.com/", "acme/demo", "release/2026.1"),
            "https://api.github.com/repos/acme/demo/branches/release%2F2026.1"
        );
        assert_eq!(
            rules_page_url("https://api.github.com/", "acme/demo", "release/2026.1", 2),
            "https://api.github.com/repos/acme/demo/rules/branches/release%2F2026.1?per_page=100&page=2"
        );
    }

    #[test]
    fn branch_protection_coalesces_contexts_and_checks_without_weakening_pins() {
        let body = serde_json::json!({
            "protected": true,
            "protection": {
                "enabled": true,
                "required_status_checks": {
                    "enforcement_level": "everyone",
                    "contexts": ["build", "lint"],
                    "checks": [
                        {"context": "build", "app_id": 15368},
                        {"context": "lint", "app_id": -1},
                        {"context": "build", "app_id": 99},
                    ]
                }
            }
        })
        .to_string();
        let parsed = coalesce_requirements(parse_branch_requirements("u", &body).unwrap());
        assert_eq!(
            parsed,
            vec![
                RequiredCheck {
                    context: "build".into(),
                    app_id: Some(99),
                },
                RequiredCheck {
                    context: "build".into(),
                    app_id: Some(15368),
                },
                RequiredCheck {
                    context: "lint".into(),
                    app_id: None,
                },
            ]
        );
    }

    #[test]
    fn unprotected_branch_yields_empty_requirements() {
        let unprotected = r#"{"protected":false}"#;
        assert!(
            parse_branch_requirements("u", unprotected)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn disabled_branch_protection_yields_empty_requirements() {
        let disabled = r#"{"protected":true,"protection":{"enabled":false}}"#;
        assert!(parse_branch_requirements("u", disabled).unwrap().is_empty());
    }

    #[test]
    fn branch_response_missing_protected_flag_fails() {
        let opaque_no_flag = r#"{"name":"main"}"#;
        assert!(parse_branch_requirements("u", opaque_no_flag).is_err());
    }

    #[test]
    fn protected_branch_missing_protection_payload_fails() {
        let opaque_protected = r#"{"protected":true}"#;
        assert!(parse_branch_requirements("u", opaque_protected).is_err());
    }

    #[test]
    fn enabled_protection_missing_required_check_lists_fails() {
        let missing_lists =
            r#"{"protected":true,"protection":{"enabled":true,"required_status_checks":{}}}"#;
        assert!(parse_branch_requirements("u", missing_lists).is_err());
    }

    #[test]
    fn rules_walker_reads_multiple_pages_and_ignores_unrelated_rules() {
        let mut page1: Vec<serde_json::Value> = (0..99)
            .map(|_| serde_json::json!({"type": "deletion"}))
            .collect();
        page1.push(serde_json::json!({
            "type": "required_status_checks",
            "parameters": {
                "required_status_checks": [
                    {"context": "unit", "integration_id": 15368}
                ]
            }
        }));
        let page2 = serde_json::json!([
            {
                "type": "required_status_checks",
                "parameters": {
                    "required_status_checks": [
                        {"context": "audit", "integration_id": null}
                    ]
                }
            }
        ]);
        let branch = serde_json::json!({"protected": false}).to_string();
        let p1 = serde_json::Value::Array(page1).to_string();
        let p2 = page2.to_string();
        let (reqs, pages) =
            walk_branch_requirements("https://api.test", "acme/demo", "main", |url| {
                if url.ends_with("/branches/main") {
                    Ok(Some(branch.clone()))
                } else if url.ends_with("page=1") {
                    Ok(Some(p1.clone()))
                } else if url.ends_with("page=2") {
                    Ok(Some(p2.clone()))
                } else {
                    Ok(None)
                }
            })
            .unwrap()
            .unwrap();
        assert_eq!(pages, 2);
        assert_eq!(
            reqs,
            vec![
                RequiredCheck {
                    context: "audit".into(),
                    app_id: None,
                },
                RequiredCheck {
                    context: "unit".into(),
                    app_id: Some(15368),
                },
            ]
        );
    }

    #[test]
    fn malformed_required_status_checks_rule_fails() {
        let malformed_rule = r#"[{"type":"required_status_checks","parameters":{}}]"#;
        assert!(parse_rules_page("u", malformed_rule).is_err());
    }

    fn run(id: u64, name: &str, conclusion: &str, app_id: Option<u64>) -> CheckRun {
        CheckRun {
            id,
            name: name.into(),
            status: "completed".into(),
            conclusion: Some(conclusion.into()),
            app: app_id.map(|id| super::super::CheckRunApp { id }),
        }
    }

    fn bot_status(
        context: &str,
        state: &str,
        login: &str,
        kind: &str,
    ) -> super::super::StatusEntry {
        super::super::StatusEntry {
            state: state.into(),
            context: Some(context.into()),
            creator: Some(
                serde_json::json!({"id": 999, "node_id": "BOT_999", "login": login, "type": kind}),
            ),
        }
    }

    #[test]
    fn required_skipped_check_run_does_not_attest_execution() {
        let reqs = [RequiredCheck {
            context: "ci/test".into(),
            app_id: None,
        }];
        let skipped = CheckRuns {
            total_count: 1,
            check_runs: vec![run(10, "ci/test", "skipped", None)],
        };
        assert_eq!(
            evaluate_requirements(
                &reqs,
                &CombinedStatus::default(),
                &skipped,
                CiState::Green,
                CachedCheckFilter::default(),
                |_| unreachable!("no App lookup expected"),
            )
            .unwrap(),
            CandidateRequirements::Unsatisfied
        );
    }

    #[test]
    fn newer_skipped_check_run_prevents_older_success_from_attesting_execution() {
        let reqs = [RequiredCheck {
            context: "ci/test".into(),
            app_id: None,
        }];
        let older_pass_newer_skip = CheckRuns {
            total_count: 2,
            check_runs: vec![
                run(10, "ci/test", "success", Some(15368)),
                run(20, "ci/test", "skipped", Some(15368)),
            ],
        };
        assert_eq!(
            evaluate_requirements(
                &reqs,
                &CombinedStatus::default(),
                &older_pass_newer_skip,
                CiState::Green,
                CachedCheckFilter::default(),
                |_| unreachable!("no App lookup expected"),
            )
            .unwrap(),
            CandidateRequirements::Unsatisfied
        );
    }

    #[test]
    fn required_neutral_run_satisfies_requirement_while_optional_skip_remains_benign() {
        let reqs = [RequiredCheck {
            context: "ci/test".into(),
            app_id: None,
        }];
        let required_neutral_optional_skip = CheckRuns {
            total_count: 2,
            check_runs: vec![
                run(11, "ci/test", "neutral", None),
                run(12, "optional/docs", "skipped", None),
            ],
        };
        assert_eq!(
            evaluate_requirements(
                &reqs,
                &CombinedStatus::default(),
                &required_neutral_optional_skip,
                CiState::Green,
                CachedCheckFilter::default(),
                |_| unreachable!("no App lookup expected"),
            )
            .unwrap(),
            CandidateRequirements::Satisfied
        );
    }

    fn pinned_status_fixture() -> (Vec<RequiredCheck>, CombinedStatus, CheckRuns) {
        let reqs = vec![
            RequiredCheck {
                context: "run-pinned".into(),
                app_id: Some(15368),
            },
            RequiredCheck {
                context: "status-a".into(),
                app_id: Some(42),
            },
            RequiredCheck {
                context: "status-b".into(),
                app_id: Some(42),
            },
        ];
        let status = CombinedStatus {
            state: "success".into(),
            statuses: vec![
                bot_status("status-a", "success", "ci-bot[bot]", "Bot"),
                bot_status("STATUS-B", "success", "ci-bot[bot]", "Bot"),
            ],
        };
        let runs = CheckRuns {
            total_count: 1,
            check_runs: vec![run(1, "run-pinned", "success", Some(15368))],
        };
        (reqs, status, runs)
    }

    #[test]
    fn pinned_run_skips_app_lookup_and_pinned_bot_status_deduplicates_lookup() {
        let (reqs, status, runs) = pinned_status_fixture();
        let mut lookups = 0usize;
        let outcome = evaluate_requirements(
            &reqs,
            &status,
            &runs,
            CiState::Green,
            CachedCheckFilter::default(),
            |slug| {
                lookups += 1;
                assert_eq!(slug, "ci-bot");
                Ok(AppResolution::Resolved(42))
            },
        )
        .unwrap();
        assert_eq!(outcome, CandidateRequirements::Satisfied);
        assert_eq!(lookups, 1, "two contexts from one Bot share one App lookup");
    }

    #[test]
    fn pinned_bot_status_from_mismatched_app_remains_unsatisfied() {
        let (reqs, status, runs) = pinned_status_fixture();
        let outcome = evaluate_requirements(
            &reqs,
            &status,
            &runs,
            CiState::Green,
            CachedCheckFilter::default(),
            |_| Ok(AppResolution::Resolved(99)),
        )
        .unwrap();
        assert_eq!(outcome, CandidateRequirements::Unsatisfied);
    }

    #[test]
    fn non_bot_status_creator_cannot_satisfy_pinned_requirement_without_lookup() {
        let reqs = [RequiredCheck {
            context: "status-a".into(),
            app_id: Some(42),
        }];
        let user_status = CombinedStatus {
            state: "success".into(),
            statuses: vec![bot_status("status-a", "success", "ci-bot[bot]", "User")],
        };
        assert_eq!(
            evaluate_requirements(
                &reqs,
                &user_status,
                &CheckRuns::default(),
                CiState::Green,
                CachedCheckFilter::default(),
                |_| unreachable!("non-Bot creator must not trigger App lookup"),
            )
            .unwrap(),
            CandidateRequirements::Unsatisfied
        );
    }

    #[test]
    fn missing_cached_app_record_marks_pinned_status_unavailable() {
        let (reqs, status, runs) = pinned_status_fixture();
        assert_eq!(
            evaluate_requirements(
                &reqs,
                &status,
                &runs,
                CiState::Green,
                CachedCheckFilter::default(),
                |_| Ok(AppResolution::CacheMiss),
            )
            .unwrap(),
            CandidateRequirements::Unavailable
        );
    }

    fn test_reviewer() -> ReviewerIdentity {
        ReviewerIdentity {
            bot: instrukt_core::github::Bot {
                id: 3,
                node_id: "BOT_3".into(),
                login: "reviewer[bot]".into(),
            },
            app_id: 30,
        }
    }

    #[test]
    fn admitted_automatic_review_delegates_unpinned_review_requirement() {
        let reviewer = test_reviewer();
        let reqs = [RequiredCheck {
            context: "instrukt/review".into(),
            app_id: None,
        }];
        assert_eq!(
            evaluate_requirements(
                &reqs,
                &CombinedStatus::default(),
                &CheckRuns::default(),
                CiState::NothingReported,
                CachedCheckFilter {
                    reviewer: Some(&reviewer),
                    contribution_bar: None,
                },
                |_| unreachable!("delegated review needs no lookup"),
            )
            .unwrap(),
            CandidateRequirements::NoneRequired
        );
    }

    #[test]
    fn admitted_automatic_review_delegates_review_requirement_pinned_to_reviewer_app_id() {
        let reviewer = test_reviewer();
        let reqs = [RequiredCheck {
            context: "instrukt/review".into(),
            app_id: Some(30),
        }];
        assert_eq!(
            evaluate_requirements(
                &reqs,
                &CombinedStatus::default(),
                &CheckRuns::default(),
                CiState::NothingReported,
                CachedCheckFilter {
                    reviewer: Some(&reviewer),
                    contribution_bar: None,
                },
                |_| unreachable!("delegated review needs no lookup"),
            )
            .unwrap(),
            CandidateRequirements::NoneRequired
        );
    }

    #[test]
    fn review_requirement_pinned_to_bot_user_id_is_not_delegated() {
        let reviewer = test_reviewer();
        let wrong_pin = [RequiredCheck {
            context: "instrukt/review".into(),
            app_id: Some(3),
        }];
        assert_eq!(
            evaluate_requirements(
                &wrong_pin,
                &CombinedStatus::default(),
                &CheckRuns::default(),
                CiState::NothingReported,
                CachedCheckFilter {
                    reviewer: Some(&reviewer),
                    contribution_bar: None,
                },
                |_| unreachable!(),
            )
            .unwrap(),
            CandidateRequirements::Unsatisfied
        );
    }

    #[test]
    fn review_requirement_stays_ordinary_ci_check_without_automatic_review() {
        let unpinned = [RequiredCheck {
            context: "instrukt/review".into(),
            app_id: None,
        }];
        assert_eq!(
            evaluate_requirements(
                &unpinned,
                &CombinedStatus::default(),
                &CheckRuns::default(),
                CiState::NothingReported,
                CachedCheckFilter::default(),
                |_| unreachable!(),
            )
            .unwrap(),
            CandidateRequirements::Unsatisfied
        );
    }
}
