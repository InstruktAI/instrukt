//! Retained NATS cluster consumer translating verified GitHub webhook facts
//! into coalesced per-project change notices
//! (`project/instrukt/spec/feature/runner/event-activation`,
//! `project/instrukt/spec/domain/runner`).
//!
//! The reaction makes zero GitHub calls and starts no sessions: it verifies
//! the webhook's repository against the project's configured GitHub repository,
//! maps each supported GitHub event type in [`map_github_view`] into in-memory
//! subject sets, and returns `Ok` so `ConsumerRuntime` acknowledges the message
//! once noted.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use instrukt_core::config::Admitted;
use instrukt_core::github;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use serde_json::{Value, json};

use super::{Consumer, Interest, ReactionError};
use crate::events::{EventEnvelope, EventHome, HomeKind, ReferenceKind, TypePattern};
use crate::transport::EventScope;
use crate::webhooks::{GithubView, github_view};

pub(crate) const CHANGE_NOTICES_CONSUMER: &str = "change-notices";

/// Coalesced GitHub subjects named for one project since its last round.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProjectNotices {
    /// Commits named by `check_run`, `check_suite`, or `status`.
    pub commits: BTreeSet<CommitSha>,
    /// Pull-request numbers named by `pull_request`.
    pub pull_requests: BTreeSet<u64>,
    /// Pull-request numbers named by `pull_request_review`,
    /// `pull_request_review_comment`, `pull_request_review_thread`, or an
    /// `issue_comment` on a pull request.
    pub review_pulls: BTreeSet<u64>,
    /// Issue or pull-request numbers named by `issues` or `issue_comment`.
    pub issues: BTreeSet<u64>,
}

impl ProjectNotices {
    pub(crate) fn is_empty(&self) -> bool {
        self.commits.is_empty()
            && self.pull_requests.is_empty()
            && self.review_pulls.is_empty()
            && self.issues.is_empty()
    }

    pub(crate) fn merge(&mut self, other: Self) {
        self.commits.extend(other.commits);
        self.pull_requests.extend(other.pull_requests);
        self.review_pulls.extend(other.review_pulls);
        self.issues.extend(other.issues);
    }
}

/// Thread-safe in-memory mailbox of coalesced GitHub change notices keyed per
/// project, shared between the `change-notices` consumer and the runner's wake
/// rounds.
#[derive(Debug, Clone, Default)]
pub(crate) struct ChangeNoticeBox {
    inner: Arc<Mutex<BTreeMap<ProjectSlug, ProjectNotices>>>,
}

impl ChangeNoticeBox {
    /// Merge `notices` for `project` into the pending set.
    pub(crate) fn record(&self, project: ProjectSlug, notices: ProjectNotices) {
        if notices.is_empty() {
            return;
        }
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.entry(project).or_default().merge(notices);
    }

    /// Take and clear all coalesced notices for `project`.
    #[cfg(test)]
    pub(crate) fn take(&self, project: &ProjectSlug) -> ProjectNotices {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(project).unwrap_or_default()
    }

    /// Take and clear all coalesced notices across every project at round start.
    pub(crate) fn take_all(&self) -> BTreeMap<ProjectSlug, ProjectNotices> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *guard)
    }
}

fn failure(error: &dyn std::fmt::Display) -> ReactionError {
    ReactionError {
        stage: CHANGE_NOTICES_CONSUMER.into(),
        detail: error.to_string(),
    }
}

/// Builds the retained `change-notices` consumer hosted by
/// [`super::ConsumerRuntime`].
///
/// Selects every inbound source event for a project home on the cluster stream
/// on every computer (`own_computer_only: false`, `external_on_reacting: false`)
/// so every computer running a project's sources notes the change independently.
pub(crate) fn consumer(
    home: &Home,
    notices: ChangeNoticeBox,
) -> Result<Consumer, crate::events::TypePatternError> {
    let home = home.clone();
    Ok(Consumer {
        name: CHANGE_NOTICES_CONSUMER.into(),
        interest: Interest {
            patterns: vec![TypePattern::parse("*")?],
            own_computer_only: false,
            external_on_reacting: false,
            subject_kinds: vec![ReferenceKind::InboundSource],
            home_kinds: vec![HomeKind::Project],
        },
        scopes: vec![EventScope::Cluster],
        reaction: Arc::new(move |event, _now| react(&home, &notices, event)),
    })
}

fn react(
    home: &Home,
    notices: &ChangeNoticeBox,
    event: &EventEnvelope,
) -> Result<Value, ReactionError> {
    let EventHome::Project(project) = &event.home else {
        return Ok(json!({"noted": 0}));
    };
    let Some(view) = github_view(event) else {
        return Ok(json!({"noted": 0}));
    };
    let Some(expected_repo) = resolve_project_repo(home, project)? else {
        return Ok(json!({"noted": 0}));
    };
    let noted = note_for_repo(notices, project, &expected_repo, &view);
    Ok(json!({"noted": usize::from(noted)}))
}

fn resolve_project_repo(
    home: &Home,
    project: &ProjectSlug,
) -> Result<Option<String>, ReactionError> {
    let admitted = match instrukt_core::config::served(home) {
        Some(admitted) => admitted,
        None => Arc::new(
            Admitted::load(home)
                .map_err(|error| failure(&error))?
                .generation,
        ),
    };
    let Some(entry) = admitted.projects().iter().find(|p| &p.slug == project) else {
        return Ok(None);
    };
    let api_url = match github::api_url(home) {
        Ok(url) => url,
        Err(error) => {
            tracing::warn!(
                event = "change_notice_github_api_url_unreadable",
                project = %project,
                error = %error
            );
            return Ok(None);
        }
    };
    match github::code_host(&entry.config, &api_url, &entry.checkout) {
        Ok(github::CodeHost::GitHub { repository }) => Ok(Some(repository)),
        Ok(github::CodeHost::Elsewhere { .. }) => Ok(None),
        Err(error) => {
            tracing::warn!(
                event = "change_notice_repository_unresolved",
                project = %project,
                error = %error
            );
            Ok(None)
        }
    }
}

fn note_for_repo(
    notices: &ChangeNoticeBox,
    project: &ProjectSlug,
    expected_repo: &str,
    view: &GithubView,
) -> bool {
    let Some(repo) = view.properties.get("repo").and_then(Value::as_str) else {
        return false;
    };
    if !repo.eq_ignore_ascii_case(expected_repo) {
        tracing::debug!(
            event = "change_notice_foreign_repo_ignored",
            project = %project,
            expected = expected_repo,
            actual = repo,
            github_event = %view.r#type
        );
        return false;
    }
    let mapped = map_github_view(view);
    if mapped.is_empty() {
        return false;
    }
    tracing::debug!(
        event = "change_notice_recorded",
        project = %project,
        github_event = %view.r#type,
        commits = mapped.commits.len(),
        pull_requests = mapped.pull_requests.len(),
        review_pulls = mapped.review_pulls.len(),
        issues = mapped.issues.len()
    );
    notices.record(project.clone(), mapped);
    true
}

/// Maps one verified GitHub webhook view to the runner subjects it names
/// (`project/instrukt/spec/feature/runner/event-activation`).
pub(crate) fn map_github_view(view: &GithubView) -> ProjectNotices {
    let mut out = ProjectNotices::default();
    let payload = &view.payload;
    match view.r#type.as_str() {
        "check_run" => {
            if let Some(sha) = parse_sha(
                payload
                    .get("check_run")
                    .and_then(|v| v.get("head_sha"))
                    .and_then(Value::as_str),
            ) {
                out.commits.insert(sha);
            }
        }
        "check_suite" => {
            if let Some(sha) = parse_sha(
                payload
                    .get("check_suite")
                    .and_then(|v| v.get("head_sha"))
                    .and_then(Value::as_str),
            ) {
                out.commits.insert(sha);
            }
        }
        "status" => {
            if let Some(sha) = parse_sha(payload.get("sha").and_then(Value::as_str)) {
                out.commits.insert(sha);
            }
        }
        "pull_request" => {
            let number = positive_u64(
                payload
                    .get("pull_request")
                    .and_then(|v| v.get("number"))
                    .or_else(|| payload.get("number")),
            );
            if let Some(number) = number {
                out.pull_requests.insert(number);
            }
        }
        "pull_request_review" | "pull_request_review_comment" | "pull_request_review_thread" => {
            if let Some(number) = positive_u64(
                payload
                    .get("pull_request")
                    .and_then(|v| v.get("number"))
                    .or_else(|| payload.get("number")),
            ) {
                out.review_pulls.insert(number);
            }
        }
        "issues" => {
            if let Some(number) = positive_u64(payload.get("issue").and_then(|v| v.get("number"))) {
                out.issues.insert(number);
            }
        }
        "issue_comment" => {
            if let Some(issue) = payload.get("issue")
                && let Some(number) = positive_u64(issue.get("number"))
            {
                out.issues.insert(number);
                // GitHub marks issue_comment deliveries on a pull request by
                // attaching a non-null `issue.pull_request` object.
                if issue.get("pull_request").is_some_and(|v| !v.is_null()) {
                    out.review_pulls.insert(number);
                }
            }
        }
        _ => {}
    }
    out
}

fn parse_sha(raw: Option<&str>) -> Option<CommitSha> {
    raw.and_then(|value| CommitSha::parse(value).ok())
}

fn positive_u64(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64).filter(|&n| n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sha(ch: char) -> Result<CommitSha, Box<dyn std::error::Error>> {
        Ok(CommitSha::parse(&ch.to_string().repeat(40))?)
    }

    fn github_envelope(
        event_type: &str,
        data: Value,
    ) -> Result<EventEnvelope, Box<dyn std::error::Error>> {
        let raw = json!({
            "id": "delivery-1",
            "type": format!("github.{event_type}"),
            "source": "ingress-host",
            "subject": "inbound_source:github:project:demo",
            "time": "2030-01-10T12:00:00Z",
            "data": data,
            "home": "project:demo",
            "home_owner": "unresolved",
            "inbound_verify": "github"
        });
        Ok(EventEnvelope::decode(&raw.to_string())?)
    }

    fn view_for(event_type: &str, data: Value) -> Result<GithubView, Box<dyn std::error::Error>> {
        let envelope = github_envelope(event_type, data)?;
        github_view(&envelope).ok_or_else(|| "expected GitHub view".into())
    }

    #[test]
    fn consumer_declares_cluster_wide_inbound_project_interest()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let c = consumer(&home, ChangeNoticeBox::default())?;
        assert_eq!(c.name, CHANGE_NOTICES_CONSUMER);
        assert_eq!(c.scopes, vec![EventScope::Cluster]);
        assert!(!c.interest.own_computer_only);
        assert!(!c.interest.external_on_reacting);
        assert_eq!(c.interest.subject_kinds, vec![ReferenceKind::InboundSource]);
        assert_eq!(c.interest.home_kinds, vec![HomeKind::Project]);
        let env = github_envelope("check_run", json!({}))?;
        assert!(
            c.interest
                .matches(&env, "other-computer", Some("ingress-host"))
        );
        Ok(())
    }

    #[test]
    fn maps_all_nine_github_event_types_and_issue_comment_on_pr()
    -> Result<(), Box<dyn std::error::Error>> {
        let c1 = sha('1')?;
        let c2 = sha('2')?;
        let c3 = sha('3')?;

        let check_run = map_github_view(&view_for(
            "check_run",
            json!({"repository": {"full_name": "acme/demo"}, "check_run": {"head_sha": c1.as_str()}}),
        )?);
        assert_eq!(check_run.commits, BTreeSet::from([c1]));
        assert!(check_run.pull_requests.is_empty());

        let check_suite = map_github_view(&view_for(
            "check_suite",
            json!({"repository": {"full_name": "acme/demo"}, "check_suite": {"head_sha": c2.as_str()}}),
        )?);
        assert_eq!(check_suite.commits, BTreeSet::from([c2]));

        let status = map_github_view(&view_for(
            "status",
            json!({"repository": {"full_name": "acme/demo"}, "sha": c3.as_str()}),
        )?);
        assert_eq!(status.commits, BTreeSet::from([c3]));

        let pr = map_github_view(&view_for(
            "pull_request",
            json!({"repository": {"full_name": "acme/demo"}, "pull_request": {"number": 12}}),
        )?);
        assert_eq!(pr.pull_requests, BTreeSet::from([12]));
        assert!(pr.review_pulls.is_empty());

        for kind in [
            "pull_request_review",
            "pull_request_review_comment",
            "pull_request_review_thread",
        ] {
            let mapped = map_github_view(&view_for(
                kind,
                json!({"repository": {"full_name": "acme/demo"}, "pull_request": {"number": 19}}),
            )?);
            assert_eq!(mapped.review_pulls, BTreeSet::from([19]), "kind={kind}");
            assert!(mapped.pull_requests.is_empty());
        }

        let issue = map_github_view(&view_for(
            "issues",
            json!({"repository": {"full_name": "acme/demo"}, "issue": {"number": 7}}),
        )?);
        assert_eq!(issue.issues, BTreeSet::from([7]));
        assert!(issue.review_pulls.is_empty());

        let plain_comment = map_github_view(&view_for(
            "issue_comment",
            json!({"repository": {"full_name": "acme/demo"}, "issue": {"number": 8}}),
        )?);
        assert_eq!(plain_comment.issues, BTreeSet::from([8]));
        assert!(plain_comment.review_pulls.is_empty());

        let pr_comment = map_github_view(&view_for(
            "issue_comment",
            json!({
                "repository": {"full_name": "acme/demo"},
                "issue": {"number": 21, "pull_request": {"url": "https://api.github.com/repos/acme/demo/pulls/21"}}
            }),
        )?);
        assert_eq!(pr_comment.issues, BTreeSet::from([21]));
        assert_eq!(pr_comment.review_pulls, BTreeSet::from([21]));
        Ok(())
    }

    #[test]
    fn coalesces_duplicates_and_ignores_unknown_and_foreign_repo_events()
    -> Result<(), Box<dyn std::error::Error>> {
        let project = ProjectSlug::parse("demo")?;
        let box_ = ChangeNoticeBox::default();
        let commit = sha('a')?;

        // Duplicate and reordered deliveries for the same commit coalesce to one entry.
        let v1 = view_for(
            "check_run",
            json!({"repository": {"full_name": "Acme/Demo"}, "check_run": {"head_sha": commit.as_str()}}),
        )?;
        let v2 = view_for(
            "status",
            json!({"repository": {"full_name": "acme/demo"}, "sha": commit.as_str()}),
        )?;
        assert!(note_for_repo(&box_, &project, "acme/demo", &v1));
        assert!(note_for_repo(&box_, &project, "acme/demo", &v2));

        // Unknown events produce empty notices.
        for unknown in ["push", "ping"] {
            let view = view_for(
                unknown,
                json!({"repository": {"full_name": "acme/demo"}, "ref": "refs/heads/main"}),
            )?;
            assert!(!note_for_repo(&box_, &project, "acme/demo", &view));
        }

        // Foreign repository payloads are ignored.
        let foreign = view_for(
            "pull_request",
            json!({"repository": {"full_name": "evil/other"}, "pull_request": {"number": 99}}),
        )?;
        assert!(!note_for_repo(&box_, &project, "acme/demo", &foreign));

        let taken = box_.take(&project);
        assert_eq!(taken.commits, BTreeSet::from([commit]));
        assert!(taken.pull_requests.is_empty());
        assert!(box_.take(&project).is_empty());
        Ok(())
    }
}
