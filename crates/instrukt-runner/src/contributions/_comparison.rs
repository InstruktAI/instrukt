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

/// The GitHub associations that identify a trusted same-repository human author,
/// matching `pull-request-review` (`review/_eligibility.rs`).
const TRUSTED_ASSOCIATIONS: [&str; 3] = ["OWNER", "MEMBER", "COLLABORATOR"];

/// Verified local and App-identity context required to classify every open PR
/// before fork routing.
pub struct ClassificationContext<'a> {
    pub todo_pulls: &'a BTreeSet<u64>,
    pub settled_pulls: &'a BTreeSet<u64>,
    /// Own configured GitHub App bots (project App, author App, reviewer App).
    pub own_app_bots: &'a [Bot],
    /// Additional trusted bot identities configured for automatic review.
    pub trusted_bots: &'a [Bot],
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

    // Determine whether head lives in the configured base repository or a fork.
    // Note: GitHub returns `head.repo: null` for a deleted fork, which is a fork.
    let head_repo_val = &pull["head"]["repo"];
    let same_repo = if head_repo_val.is_null() {
        false
    } else if let Some(full_name) = head_repo_val["full_name"].as_str() {
        full_name.eq_ignore_ascii_case(repository)
    } else {
        return ContributionPullClass::Unresolved {
            number: Some(number),
            reason: "pull request `head.repo` is missing `full_name`".into(),
        };
    };

    if same_repo {
        match user_type {
            "User" => {
                let Some(assoc) = pull["author_association"].as_str() else {
                    return ContributionPullClass::Unresolved {
                        number: Some(number),
                        reason: "same-repository human author is missing `author_association`"
                            .into(),
                    };
                };
                if TRUSTED_ASSOCIATIONS.contains(&assoc) {
                    return ContributionPullClass::TrustedSameRepo { number };
                }
            }
            "Bot" if ctx.trusted_bots.iter().any(|bot| bot.matches(user)) => {
                return ContributionPullClass::TrustedSameRepo { number };
            }
            _ => {}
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
    let evaluation = _bar::evaluate(&comparison, &candidate.title, &candidate.body, bar);
    Ok(ComparedContribution {
        candidate,
        comparison,
        comparison_digest: digest,
        evaluation,
    })
}
