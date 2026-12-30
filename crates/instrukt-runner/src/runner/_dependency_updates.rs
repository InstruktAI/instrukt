//! Pure classification of open dependency-update branches and pull requests
//! into `runner.dependency_update_waiting` state events
//! (`event-activation`, Dependency-update observation).

use std::collections::BTreeMap;
use std::str::FromStr;

use instrukt_core::github;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use jiff::{SignedDuration, Timestamp};
use serde_json::Value;

use super::RunnerContext;
use crate::ci::{self, CiState, CommitChecks};
use crate::event_log::DbEventLog;
use crate::events::{DependencyCheckKind, DependencyFailure, DependencyUpdateReason, Event};
use crate::state::RunnerState;

/// Exact GitHub pull-request label marking a dependency update held for an
/// agent to settle (`event-activation`, Dependency-update observation).
pub(crate) const DEPENDENCY_HOLD_LABEL: &str = "needs-agent";

/// Minimum open age at a sweep before an unlabelled, non-failing dependency
/// pull request is reported `stalled` (safety net past typical release-age
/// waits and bot automerge latency).
pub(crate) const DEPENDENCY_STALL_AGE: SignedDuration = SignedDuration::from_hours(7 * 24);

/// Relevant structured metadata of one open non-fork repository pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DependencyPull {
    pub(crate) number: u64,
    pub(crate) branch: String,
    pub(crate) head: CommitSha,
    pub(crate) draft: bool,
    pub(crate) has_hold_label: bool,
    pub(crate) created_at: Option<Timestamp>,
}

/// Indexes open pull requests whose head branch belongs to `repository` by
/// `(head.ref, head.sha)`. If multiple pull requests share the same pair,
/// the lowest-numbered pull request wins deterministically.
pub(crate) fn match_dependency_pulls(
    pulls: &[Value],
    repository: &str,
) -> BTreeMap<(String, CommitSha), DependencyPull> {
    let mut matched: BTreeMap<(String, CommitSha), DependencyPull> = BTreeMap::new();
    for pull in pulls {
        let Some(number) = pull["number"].as_u64() else {
            continue;
        };
        if pull["head"]["repo"]["full_name"].as_str() != Some(repository) {
            continue;
        }
        let Some(branch) = pull["head"]["ref"].as_str().map(str::to_owned) else {
            continue;
        };
        let Some(head) = pull["head"]["sha"]
            .as_str()
            .and_then(|sha| CommitSha::parse(sha).ok())
        else {
            continue;
        };
        let draft = pull["draft"] == Value::Bool(true);
        let has_hold_label = pull["labels"].as_array().is_some_and(|labels| {
            labels.iter().any(|label| {
                label["name"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(DEPENDENCY_HOLD_LABEL))
            })
        });
        let created_at = pull["created_at"]
            .as_str()
            .and_then(|raw| Timestamp::from_str(raw).ok());
        let key = (branch.clone(), head.clone());
        let candidate = DependencyPull {
            number,
            branch,
            head,
            draft,
            has_hold_label,
            created_at,
        };
        match matched.get(&key) {
            Some(existing) if existing.number <= candidate.number => {}
            _ => {
                matched.insert(key, candidate);
            }
        }
    }
    matched
}

/// Classifies one selected dependency-update branch head against its CI state
/// and optional matching open repository pull request.
pub(crate) fn classify_dependency_update(
    project: &ProjectSlug,
    branch: &str,
    head: &CommitSha,
    checks: Option<&CommitChecks>,
    pull: Option<&DependencyPull>,
    sweep: bool,
    now: Timestamp,
) -> Option<Event> {
    if pull.is_some_and(|p| p.draft) {
        return None;
    }
    if let Some(checks) = checks
        && checks.state == CiState::Red
        && !checks.has_running_checks
    {
        let mut failed: Vec<DependencyFailure> = Vec::new();
        for run in &checks.failed_checks {
            failed.push(DependencyFailure {
                kind: DependencyCheckKind::CheckRun,
                id: Some(run.id),
                name: run.name.clone(),
                conclusion: run.conclusion.clone(),
            });
        }
        for status in &checks.failed_statuses {
            failed.push(DependencyFailure {
                kind: DependencyCheckKind::Status,
                id: status.id,
                name: status
                    .context
                    .clone()
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| "status".to_owned()),
                conclusion: Some(status.state.clone()),
            });
        }
        failed.sort();
        failed.dedup();
        return Some(Event::DependencyUpdateWaiting {
            project: project.clone(),
            branch: branch.to_owned(),
            head: head.clone(),
            pull_request: pull.map(|p| p.number),
            reason: DependencyUpdateReason::Failing,
            failed,
        });
    }
    if let Some(pull) = pull
        && pull.has_hold_label
        && let Some(checks) = checks
        && (checks.state == CiState::Green || (sweep && checks.state == CiState::NothingReported))
    {
        return Some(Event::DependencyUpdateWaiting {
            project: project.clone(),
            branch: branch.to_owned(),
            head: head.clone(),
            pull_request: Some(pull.number),
            reason: DependencyUpdateReason::Held,
            failed: Vec::new(),
        });
    }
    if sweep
        && let Some(pull) = pull
        && let Some(created_at) = pull.created_at
        && now.duration_since(created_at) >= DEPENDENCY_STALL_AGE
    {
        return Some(Event::DependencyUpdateWaiting {
            project: project.clone(),
            branch: branch.to_owned(),
            head: head.clone(),
            pull_request: Some(pull.number),
            reason: DependencyUpdateReason::Stalled,
            failed: Vec::new(),
        });
    }
    None
}

pub(super) enum DependencyPullsFetch {
    Fetched(Vec<Value>),
    Unauthorized,
    Transient,
}

pub(super) struct DependencyPullsTarget<'a> {
    pub(super) project: &'a ProjectSlug,
    pub(super) api_url: &'a str,
    pub(super) repository: &'a str,
}

pub(super) fn fetch_dependency_pulls(
    cx: &RunnerContext<'_>,
    state: &RunnerState,
    target: &DependencyPullsTarget<'_>,
    gate: &instrukt_outside::Gate,
    clock: &dyn Fn() -> Timestamp,
    now: Timestamp,
) -> DependencyPullsFetch {
    let DependencyPullsTarget {
        project,
        api_url,
        repository,
    } = *target;
    let Some(credentials) = &cx.wiring.github_credentials else {
        tracing::warn!(
            event = "dependency_pulls_unavailable",
            project = %project,
            cause = "work credential capability unavailable"
        );
        return DependencyPullsFetch::Unauthorized;
    };
    let credential =
        match credentials.credential(repository, github::Operation::ReviewRead, clock()) {
            Ok(credential) => credential,
            Err(error) => {
                if let github::AppError::RateLimited { until: Some(until) } = &error {
                    gate.pace_until(
                        &ci::source_gate_key(project),
                        instrukt_outside::Reason::RateLimited,
                        *until,
                    );
                }
                let transient = matches!(
                    error,
                    github::AppError::Unreachable | github::AppError::RateLimited { .. }
                );
                tracing::warn!(
                    event = "dependency_pulls_credential_unavailable",
                    project = %project,
                    error = %error
                );
                return if transient {
                    DependencyPullsFetch::Transient
                } else {
                    DependencyPullsFetch::Unauthorized
                };
            }
        };
    let mut interval = None;
    let listed = crate::review::open_pulls(
        &crate::review::OpenPullsRequest {
            state,
            project,
            api_url,
            repository,
            token: credential.token(),
            gate,
            meter: cx.meter,
            caller: "runner.dependency.observe",
        },
        &mut interval,
    );
    if let Some(seconds) = interval
        && let Ok(until) = now.checked_add(SignedDuration::from_secs(seconds))
    {
        gate.pace_until(
            &ci::source_gate_key(project),
            instrukt_outside::Reason::RateLimited,
            until,
        );
    }
    match listed {
        Ok(pulls) => DependencyPullsFetch::Fetched(pulls),
        Err(err) => {
            let unauthorized = matches!(
                err,
                ci::CiError::Status {
                    status: 401 | 403,
                    ..
                }
            );
            match &err {
                ci::CiError::Status { status, .. } => {
                    credentials.observe_http_status(
                        repository,
                        github::Operation::ReviewRead,
                        *status,
                        false,
                    );
                }
                ci::CiError::RateLimited { status, .. } => {
                    credentials.observe_http_status(
                        repository,
                        github::Operation::ReviewRead,
                        *status,
                        true,
                    );
                }
                _ => {}
            }
            tracing::warn!(
                event = "dependency_pulls_unreadable",
                project = %project,
                error = %err
            );
            if unauthorized {
                DependencyPullsFetch::Unauthorized
            } else {
                DependencyPullsFetch::Transient
            }
        }
    }
}

pub(super) struct DependencyEmitInput<'a> {
    pub(super) target: DependencyPullsTarget<'a>,
    pub(super) deps: &'a [(String, CommitSha)],
    pub(super) ci_results: &'a BTreeMap<CommitSha, CommitChecks>,
    pub(super) reviewer_bot: Option<&'a github::Bot>,
    pub(super) pulls: Option<&'a [Value]>,
    pub(super) pulls_refreshed: bool,
    pub(super) sweep: bool,
    pub(super) now: Timestamp,
}

pub(super) fn emit_dependency_updates(
    state: &RunnerState,
    log: &DbEventLog,
    input: &DependencyEmitInput<'_>,
) {
    let DependencyPullsTarget {
        project,
        api_url,
        repository,
    } = input.target;
    let pull_map = input
        .pulls
        .map(|items| match_dependency_pulls(items, repository));
    for (branch, dep_sha) in input.deps {
        let fresh = input.ci_results.get(dep_sha);
        let cached = if fresh.is_none() && (input.pulls_refreshed || input.sweep) {
            match ci::cached_commit_checks(
                state,
                project,
                api_url,
                repository,
                dep_sha,
                input.reviewer_bot,
            ) {
                Ok(cached) => cached,
                Err(error) => {
                    tracing::warn!(
                        event = "ci_cached_checks_unreadable",
                        project = %project,
                        commit = %dep_sha,
                        error = %error
                    );
                    None
                }
            }
        } else {
            None
        };
        let checks = fresh.or(cached.as_ref());
        let pull = pull_map
            .as_ref()
            .and_then(|map| map.get(&(branch.clone(), dep_sha.clone())));
        if let Some(event) = classify_dependency_update(
            project,
            branch,
            dep_sha,
            checks,
            pull,
            input.sweep,
            input.now,
        ) && !matches!(log.is_logged(&event), Ok(true))
            && let Err(err) = log.log(&event)
        {
            tracing::warn!(
                event = "event_not_logged",
                name = event.name(),
                project = %project,
                error = %err
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci::{CheckRun, StatusEntry};
    use serde_json::json;

    fn project() -> ProjectSlug {
        ProjectSlug::parse("demo").unwrap()
    }

    fn sha(ch: char) -> CommitSha {
        CommitSha::parse(&ch.to_string().repeat(40)).unwrap()
    }

    fn now() -> Timestamp {
        Timestamp::from_str("2030-01-10T00:00:00Z").unwrap()
    }

    fn checks(state: CiState) -> CommitChecks {
        CommitChecks {
            state,
            failed_checks: Vec::new(),
            failed_statuses: Vec::new(),
            has_running_checks: false,
            review_status: None,
        }
    }

    #[test]
    fn failing_waits_for_running_checks_and_includes_both_check_runs_and_statuses() {
        let head = sha('a');
        let mut red_running = checks(CiState::Red);
        red_running.has_running_checks = true;
        red_running.failed_checks.push(CheckRun {
            id: 1,
            name: "audit".into(),
            status: "completed".into(),
            conclusion: Some("failure".into()),
            app: None,
        });
        assert_eq!(
            classify_dependency_update(
                &project(),
                "renovate/foo-2.x",
                &head,
                Some(&red_running),
                None,
                false,
                now()
            ),
            None
        );

        let mut red_done = red_running;
        red_done.has_running_checks = false;
        red_done.failed_statuses.push(StatusEntry {
            id: Some(42),
            state: "failure".into(),
            context: Some("renovate/artifacts".into()),
            creator: None,
        });
        let event = classify_dependency_update(
            &project(),
            "renovate/foo-2.x",
            &head,
            Some(&red_done),
            None,
            false,
            now(),
        )
        .unwrap();
        assert_eq!(
            event,
            Event::DependencyUpdateWaiting {
                project: project(),
                branch: "renovate/foo-2.x".into(),
                head: head.clone(),
                pull_request: None,
                reason: DependencyUpdateReason::Failing,
                failed: vec![
                    DependencyFailure {
                        kind: DependencyCheckKind::CheckRun,
                        id: Some(1),
                        name: "audit".into(),
                        conclusion: Some("failure".into()),
                    },
                    DependencyFailure {
                        kind: DependencyCheckKind::Status,
                        id: Some(42),
                        name: "renovate/artifacts".into(),
                        conclusion: Some("failure".into()),
                    },
                ],
            }
        );

        // Repeating the same run keeps the same occurrence_id, while a failed
        // rerun (new run id) produces a distinct occurrence_id as fresh evidence.
        let mut red_rerun = red_done.clone();
        red_rerun.failed_checks[0].id = 2;
        let rerun_event = classify_dependency_update(
            &project(),
            "renovate/foo-2.x",
            &head,
            Some(&red_rerun),
            None,
            false,
            now(),
        )
        .unwrap();
        assert_ne!(event.occurrence_id(), rerun_event.occurrence_id());
    }

    #[test]
    fn held_requires_hold_label_and_green_or_sweep_no_ci_and_skips_drafts() {
        let head = sha('b');
        let pulls = vec![
            json!({
                "number": 12,
                "draft": false,
                "labels": [{"name": "Needs-Agent"}],
                "created_at": "2030-01-09T00:00:00Z",
                "head": {"ref": "renovate/bar-2.x", "sha": head.as_str(), "repo": {"full_name": "acme/demo"}}
            }),
            json!({
                "number": 13,
                "draft": true,
                "labels": [{"name": "needs-agent"}],
                "created_at": "2030-01-01T00:00:00Z",
                "head": {"ref": "renovate/draft-2.x", "sha": sha('c').as_str(), "repo": {"full_name": "acme/demo"}}
            }),
        ];
        let map = match_dependency_pulls(&pulls, "acme/demo");
        let pull = map.get(&("renovate/bar-2.x".into(), head.clone()));
        assert_eq!(
            classify_dependency_update(
                &project(),
                "renovate/bar-2.x",
                &head,
                Some(&checks(CiState::Pending)),
                pull,
                false,
                now()
            ),
            None
        );
        assert_eq!(
            classify_dependency_update(
                &project(),
                "renovate/bar-2.x",
                &head,
                Some(&checks(CiState::NothingReported)),
                pull,
                false,
                now()
            ),
            None
        );
        let held_green = classify_dependency_update(
            &project(),
            "renovate/bar-2.x",
            &head,
            Some(&checks(CiState::Green)),
            pull,
            false,
            now(),
        )
        .unwrap();
        assert_eq!(
            held_green,
            Event::DependencyUpdateWaiting {
                project: project(),
                branch: "renovate/bar-2.x".into(),
                head: head.clone(),
                pull_request: Some(12),
                reason: DependencyUpdateReason::Held,
                failed: Vec::new(),
            }
        );
        assert!(
            classify_dependency_update(
                &project(),
                "renovate/bar-2.x",
                &head,
                Some(&checks(CiState::NothingReported)),
                pull,
                true,
                now()
            )
            .is_some()
        );
        let draft_head = sha('c');
        let draft = map.get(&("renovate/draft-2.x".into(), draft_head.clone()));
        assert_eq!(
            classify_dependency_update(
                &project(),
                "renovate/draft-2.x",
                &draft_head,
                Some(&checks(CiState::Green)),
                draft,
                true,
                now()
            ),
            None
        );
    }

    #[test]
    fn stalled_emits_only_at_sweep_after_seven_days_and_ignores_young_unlabelled_green_prs() {
        let head = sha('d');
        let pull = DependencyPull {
            number: 40,
            branch: "renovate/baz-1.x".into(),
            head: head.clone(),
            draft: false,
            has_hold_label: false,
            created_at: Some(Timestamp::from_str("2030-01-03T00:00:00Z").unwrap()),
        };
        // 12 hours after creation: unlabelled green PR stays untouched so bot can automerge.
        let twelve_hours = Timestamp::from_str("2030-01-03T12:00:00Z").unwrap();
        assert_eq!(
            classify_dependency_update(
                &project(),
                "renovate/baz-1.x",
                &head,
                Some(&checks(CiState::Green)),
                Some(&pull),
                true,
                twelve_hours
            ),
            None
        );
        // At 7 days, non-sweep does not emit stalled; sweep does.
        assert_eq!(
            classify_dependency_update(
                &project(),
                "renovate/baz-1.x",
                &head,
                Some(&checks(CiState::Green)),
                Some(&pull),
                false,
                now()
            ),
            None
        );
        let stalled = classify_dependency_update(
            &project(),
            "renovate/baz-1.x",
            &head,
            Some(&checks(CiState::Green)),
            Some(&pull),
            true,
            now(),
        )
        .unwrap();
        assert_eq!(
            stalled,
            Event::DependencyUpdateWaiting {
                project: project(),
                branch: "renovate/baz-1.x".into(),
                head,
                pull_request: Some(40),
                reason: DependencyUpdateReason::Stalled,
                failed: Vec::new(),
            }
        );
        // Occurrence ID for stalled is independent of commit head so rebases do not spam.
        let rebased = Event::DependencyUpdateWaiting {
            project: project(),
            branch: "renovate/baz-1.x".into(),
            head: sha('e'),
            pull_request: Some(40),
            reason: DependencyUpdateReason::Stalled,
            failed: Vec::new(),
        };
        assert_eq!(stalled.occurrence_id(), rebased.occurrence_id());
    }
}
