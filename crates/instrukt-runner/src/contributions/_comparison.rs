//! Outside pull-request classification and isolated comparison orchestration
//! (`project/instrukt/spec/feature/runner/outside-contributions`, "Outside pull requests").

use std::collections::BTreeSet;

use instrukt_core::config::ContributionBar;
use instrukt_core::git::{
    ComparisonError, ComparisonLimits, IsolatedComparison, IsolatedComparisonRequest,
    compare_pull_isolated,
};
use instrukt_core::github::Bot;
use instrukt_core::ids::{CommitSha, ComparisonDigest};
use serde_json::Value;

use super::_bar::{self, BarEvaluation};
use crate::review::{is_same_repo_pull, is_trusted_human_association};

/// Verified local and App-identity context required to classify every open PR
/// before fork routing.
pub struct ClassificationContext<'a> {
    pub todo_pulls: &'a BTreeSet<u64>,
    pub settled_pulls: &'a BTreeSet<u64>,
    /// Own configured GitHub App bots (project App, author App, reviewer App).
    pub own_app_bots: &'a [Bot],
}

/// One open pull request classified as an outside contribution eligible for
/// isolated comparison against the committed contribution bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsidePullCandidate {
    pub number: u64,
    pub head: CommitSha,
    pub target_branch: String,
    pub source_url: String,
    pub contributor_login: String,
    pub title: String,
    pub body: String,
}

/// Complete, mutually exclusive classification of one open pull request under
/// outside-contribution rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContributionPullClass {
    Draft,
    /// Already adopted or declined in `contribution_settlements`: remains
    /// excluded on later pushes even if another PR shares its commit SHA.
    Settled {
        number: u64,
    },
    /// Owned by a todo's work lifecycle.
    TodoOwned {
        number: u64,
    },
    /// Opened by a verified dependency-update bot declared in `dependency_bots`.
    DependencyBot {
        number: u64,
    },
    /// Opened by one of this project's own configured GitHub Apps (including reviewer).
    OwnAppBot {
        number: u64,
    },
    /// Same-repository pull request from a trusted human or trusted bot.
    TrustedSameRepo {
        number: u64,
    },
    /// Missing required identity or metadata: never silently classified as
    /// outside or trusted.
    Unresolved {
        number: Option<u64>,
        reason: String,
    },
    /// Outside pull request (fork OR same-repository outside author).
    Outside(OutsidePullCandidate),
}

/// Classifies one GitHub pull-request JSON object before fork routing:
/// evaluates draft state, work's terminal settlement and todo ownership,
/// verified dependency bots, own configured App bots, and trusted same-repo
/// actors before routing forks and outside authors to intake.
pub fn classify_pull(
    pull: &Value,
    repository: &str,
    bar: &ContributionBar,
    ctx: &ClassificationContext<'_>,
) -> ContributionPullClass {
    let Some(number) = pull["number"].as_u64().filter(|&n| n > 0) else {
        return ContributionPullClass::Unresolved {
            number: None,
            reason: "pull request is missing positive numeric `number`".into(),
        };
    };
    if pull["draft"] == Value::Bool(true) {
        return ContributionPullClass::Draft;
    }
    if ctx.settled_pulls.contains(&number) {
        return ContributionPullClass::Settled { number };
    }
    if ctx.todo_pulls.contains(&number) {
        return ContributionPullClass::TodoOwned { number };
    }

    let user = &pull["user"];
    let Some(user_type) = user["type"].as_str() else {
        return ContributionPullClass::Unresolved {
            number: Some(number),
            reason: "pull request author is missing `user.type`".into(),
        };
    };
    let Some(login) = user["login"].as_str().filter(|s| !s.is_empty()) else {
        return ContributionPullClass::Unresolved {
            number: Some(number),
            reason: "pull request author is missing `user.login`".into(),
        };
    };

    if user_type == "Bot" {
        if bar.dependency_bots.iter().any(|bot| bot.matches(user)) {
            return ContributionPullClass::DependencyBot { number };
        }
        if ctx.own_app_bots.iter().any(|bot| bot.matches(user)) {
            return ContributionPullClass::OwnAppBot { number };
        }
    }

    let Some(head) = pull["head"]["sha"]
        .as_str()
        .and_then(|sha| CommitSha::parse(sha).ok())
    else {
        return ContributionPullClass::Unresolved {
            number: Some(number),
            reason: "pull request is missing valid `head.sha`".into(),
        };
    };
    let Some(target_branch) = pull["base"]["ref"].as_str().filter(|s| !s.is_empty()) else {
        return ContributionPullClass::Unresolved {
            number: Some(number),
            reason: "pull request is missing `base.ref`".into(),
        };
    };

    // Share the same-repository and trusted-author predicates with automatic review.
    let Some(same_repo) = is_same_repo_pull(pull, repository) else {
        return ContributionPullClass::Unresolved {
            number: Some(number),
            reason: "pull request `head.repo` is missing `full_name`".into(),
        };
    };

    if same_repo && user_type == "User" {
        let Some(assoc) = pull["author_association"].as_str() else {
            return ContributionPullClass::Unresolved {
                number: Some(number),
                reason: "same-repository human author is missing `author_association`".into(),
            };
        };
        if is_trusted_human_association(assoc) {
            return ContributionPullClass::TrustedSameRepo { number };
        }
    }

    let source_url = pull["html_url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://github.com/{repository}/pull/{number}"));
    let title = pull["title"].as_str().unwrap_or_default().to_owned();
    let body = pull["body"].as_str().unwrap_or_default().to_owned();

    ContributionPullClass::Outside(OutsidePullCandidate {
        number,
        head,
        target_branch: target_branch.to_owned(),
        source_url,
        contributor_login: login.to_owned(),
        title,
        body,
    })
}

/// Complete verified comparison and mechanical bar evaluation for one outside
/// pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparedContribution {
    pub candidate: OutsidePullCandidate,
    pub comparison: IsolatedComparison,
    pub comparison_digest: ComparisonDigest,
    pub evaluation: BarEvaluation,
}

/// Executes an isolated bare-Git comparison for `candidate` against `remote_url`
/// and evaluates the committed `bar`.
pub fn compare_candidate(
    remote_url: &str,
    repository: &str,
    candidate: OutsidePullCandidate,
    bar: &ContributionBar,
    auth_token: Option<&str>,
    limits: ComparisonLimits,
) -> Result<ComparedContribution, ComparisonError> {
    let comparison = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url,
        pull_number: candidate.number,
        expected_head: &candidate.head,
        target_branch: &candidate.target_branch,
        auth_token,
        limits,
    })?;
    let digest = _bar::comparison_digest(&_bar::ComparisonDigestInput {
        repository,
        pull_number: candidate.number,
        head: &comparison.head,
        target_branch: &candidate.target_branch,
        merge_base: &comparison.merge_base,
        title: &candidate.title,
        body: &candidate.body,
        bar,
    });
    let evaluation = _bar::evaluate(&comparison, &candidate.title, &candidate.body, bar)
        .map_err(|err| ComparisonError::ResourceLimit(err.to_string()))?;
    Ok(ComparedContribution {
        candidate,
        comparison,
        comparison_digest: digest,
        evaluation,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    struct SampleActor<'a> {
        user_type: &'a str,
        login: &'a str,
        id: u64,
        node_id: &'a str,
        assoc: Option<&'a str>,
    }

    fn bar() -> ContributionBar {
        ContributionBar {
            max_changed_bytes: 100,
            required_headings: vec!["## Problem".into()],
            protected_paths: Vec::new(),
            judged_requirements: Vec::new(),
            dependency_bots: vec![Bot {
                login: "dependabot[bot]".into(),
                id: 49_699_333,
                node_id: "MDM6Qm90NDk2OTkzMzM=".into(),
            }],
        }
    }

    fn sample_pr(number: u64, draft: bool, actor: SampleActor<'_>, head_repo: Value) -> Value {
        json!({
            "number": number,
            "draft": draft,
            "title": "Sample PR",
            "body": "## Problem\nFix.\n",
            "html_url": format!("https://github.com/acme/widget/pull/{number}"),
            "author_association": actor.assoc,
            "user": {
                "type": actor.user_type,
                "login": actor.login,
                "id": actor.id,
                "node_id": actor.node_id,
            },
            "head": {
                "sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "ref": "feature",
                "repo": head_repo,
            },
            "base": {
                "ref": "main",
                "sha": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            }
        })
    }

    fn run_classify(pr: &Value) -> ContributionPullClass {
        let todo_pulls = BTreeSet::from([3u64]);
        let settled_pulls = BTreeSet::from([2u64]);
        let own_bots = vec![Bot {
            login: "acme-reviewer[bot]".into(),
            id: 1001,
            node_id: "BOT_OWN".into(),
        }];
        let ctx = ClassificationContext {
            todo_pulls: &todo_pulls,
            settled_pulls: &settled_pulls,
            own_app_bots: &own_bots,
        };
        classify_pull(pr, "acme/widget", &bar(), &ctx)
    }

    fn outsider() -> SampleActor<'static> {
        SampleActor {
            user_type: "User",
            login: "ext",
            id: 10,
            node_id: "U10",
            assoc: Some("NONE"),
        }
    }

    #[test]
    fn draft_pull_is_classified_as_draft() {
        let pr = sample_pr(
            1,
            true,
            outsider(),
            json!({ "full_name": "outsider/widget" }),
        );
        assert_eq!(run_classify(&pr), ContributionPullClass::Draft);
    }

    #[test]
    fn settled_pull_stays_excluded_even_on_fork_push() {
        let pr = sample_pr(
            2,
            false,
            outsider(),
            json!({ "full_name": "outsider/widget" }),
        );
        assert_eq!(
            run_classify(&pr),
            ContributionPullClass::Settled { number: 2 }
        );
    }

    #[test]
    fn todo_owned_pull_is_classified_as_todo_owned() {
        let pr = sample_pr(3, false, outsider(), json!({ "full_name": "acme/widget" }));
        assert_eq!(
            run_classify(&pr),
            ContributionPullClass::TodoOwned { number: 3 }
        );
    }

    #[test]
    fn declared_dependency_bot_is_classified_as_dependency_bot() {
        let pr = sample_pr(
            4,
            false,
            SampleActor {
                user_type: "Bot",
                login: "dependabot[bot]",
                id: 49_699_333,
                node_id: "MDM6Qm90NDk2OTkzMzM=",
                assoc: Some("NONE"),
            },
            json!({ "full_name": "acme/widget" }),
        );
        assert_eq!(
            run_classify(&pr),
            ContributionPullClass::DependencyBot { number: 4 }
        );
    }

    #[test]
    fn own_configured_app_bot_is_classified_as_own_app_bot() {
        let pr = sample_pr(
            5,
            false,
            SampleActor {
                user_type: "Bot",
                login: "acme-reviewer[bot]",
                id: 1001,
                node_id: "BOT_OWN",
                assoc: Some("NONE"),
            },
            json!({ "full_name": "acme/widget" }),
        );
        assert_eq!(
            run_classify(&pr),
            ContributionPullClass::OwnAppBot { number: 5 }
        );
    }

    #[test]
    fn same_repo_collaborator_human_is_trusted() {
        let pr = sample_pr(
            6,
            false,
            SampleActor {
                user_type: "User",
                login: "alice",
                id: 20,
                node_id: "U20",
                assoc: Some("COLLABORATOR"),
            },
            json!({ "full_name": "acme/widget" }),
        );
        assert_eq!(
            run_classify(&pr),
            ContributionPullClass::TrustedSameRepo { number: 6 }
        );
    }

    #[test]
    fn missing_author_association_on_same_repo_is_unresolved() {
        let pr = sample_pr(
            8,
            false,
            SampleActor {
                user_type: "User",
                login: "alice",
                id: 20,
                node_id: "U20",
                assoc: None,
            },
            json!({ "full_name": "acme/widget" }),
        );
        assert!(matches!(
            run_classify(&pr),
            ContributionPullClass::Unresolved {
                number: Some(8),
                ..
            }
        ));
    }

    #[test]
    fn fork_pull_from_owner_routes_to_outside() {
        let pr = sample_pr(
            9,
            false,
            SampleActor {
                user_type: "User",
                login: "owner-fork",
                id: 30,
                node_id: "U30",
                assoc: Some("OWNER"),
            },
            json!({ "full_name": "outsider/widget" }),
        );
        assert!(matches!(
            run_classify(&pr),
            ContributionPullClass::Outside(c) if c.number == 9
        ));
    }

    #[test]
    fn deleted_fork_with_null_head_repo_routes_to_outside() {
        let pr = sample_pr(10, false, outsider(), Value::Null);
        assert!(matches!(
            run_classify(&pr),
            ContributionPullClass::Outside(c) if c.number == 10
        ));
    }

    #[test]
    fn same_repo_first_time_contributor_routes_to_outside() {
        let pr = sample_pr(
            11,
            false,
            SampleActor {
                user_type: "User",
                login: "first-timer",
                id: 32,
                node_id: "U32",
                assoc: Some("FIRST_TIME_CONTRIBUTOR"),
            },
            json!({ "full_name": "acme/widget" }),
        );
        assert!(matches!(
            run_classify(&pr),
            ContributionPullClass::Outside(c) if c.number == 11
        ));
    }
}
