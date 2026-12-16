//! Canonical-branch required-check acquisition and typed parsing
//! (`integration-gate`, "Candidate and verification"; `event-activation`,
//! "Sources and reactions").
//!
//! Reads both of GitHub's applicable views for the canonical branch — classic
//! branch protection (`GET /repos/{owner}/{repo}/branches/{branch}`) and
//! active branch rules (`GET /repos/{owner}/{repo}/rules/branches/{branch}`)
//! — through one shared live/cache walker. Missing, opaque, or malformed
//! responses fail closed as unavailable rather than synthesizing empty
//! requirements.

use std::collections::BTreeSet;

use instrukt_core::ids::{CommitSha, ProjectSlug};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;

use super::{
    CiClient, CiError, CommitChecks, StatusRoute, Validators, load_validators, parse,
    walk_commit_checks,
};
use crate::state::RunnerState;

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

/// Lock-free read of the active candidate's cached CI evidence and canonical
/// branch requirements from `request_validators` (zero GitHub calls).
pub fn cached_candidate_checks(
    state: &RunnerState,
    project: &ProjectSlug,
    api_url: &str,
    repository: &str,
    commit: &CommitSha,
    canonical_branch: &str,
    reviewer: Option<&instrukt_core::github::Bot>,
) -> Result<Option<CommitChecks>, CiError> {
    let validators = load_validators(state, project)?;
    let base = format!(
        "{}/repos/{repository}/commits/{commit}",
        api_url.trim_end_matches('/')
    );
    let Some(checks) = walk_commit_checks(&base, StatusRoute::Listing, reviewer, |url| {
        Ok(validators.answers.get(url).map(|entry| entry.body.clone()))
    })?
    else {
        return Ok(None);
    };
    let _requirements = walk_branch_requirements(api_url, repository, canonical_branch, |url| {
        Ok(validators.answers.get(url).map(|entry| entry.body.clone()))
    })?;
    Ok(Some(checks))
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
    fn unprotected_or_disabled_protection_yields_empty_while_opaque_fails() {
        let unprotected = r#"{"protected":false}"#;
        assert!(
            parse_branch_requirements("u", unprotected)
                .unwrap()
                .is_empty()
        );

        let disabled = r#"{"protected":true,"protection":{"enabled":false}}"#;
        assert!(parse_branch_requirements("u", disabled).unwrap().is_empty());

        let opaque_no_flag = r#"{"name":"main"}"#;
        assert!(parse_branch_requirements("u", opaque_no_flag).is_err());

        let opaque_protected = r#"{"protected":true}"#;
        assert!(parse_branch_requirements("u", opaque_protected).is_err());

        let missing_lists =
            r#"{"protected":true,"protection":{"enabled":true,"required_status_checks":{}}}"#;
        assert!(parse_branch_requirements("u", missing_lists).is_err());
    }

    #[test]
    fn rules_walker_reads_multiple_pages_ignores_unrelated_rules_and_rejects_malformed() {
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

        let malformed_rule = r#"[{"type":"required_status_checks","parameters":{}}]"#;
        assert!(parse_rules_page("u", malformed_rule).is_err());
    }
}
