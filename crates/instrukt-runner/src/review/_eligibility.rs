//! Which pull requests enter automatic review vs. contributor pull-request
//! intake (`pull-request-review`, `contributor-pull-requests`): a pure total
//! 3-way partition of one pull request as GitHub lists it and the configured
//! identities.

use std::collections::BTreeSet;

use instrukt_core::ids::CommitSha;
use serde_json::Value;

use crate::interfaces::ReviewIdentities;

/// The kind of trusted GitHub author who opened an eligible pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrustedAuthor {
    /// A GitHub `User` whose repository association is in [`TRUSTED_ASSOCIATIONS`].
    Human,
    /// A configured GitHub App bot identity.
    Bot,
}

/// An eligible pull request at its current head, with its classified author kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Eligible {
    pub number: u64,
    pub head: CommitSha,
    pub base: Option<CommitSha>,
    pub head_branch: String,
    pub base_branch: String,
    pub author: TrustedAuthor,
}

/// An outside pull request (from a fork or untrusted author) eligible for
/// staged contributor pull-request intake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OutsidePull {
    pub number: u64,
    pub head: CommitSha,
}

/// Why a pull request's head is not reviewed automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ineligible {
    Draft,
    /// A todo's work lifecycle reviews it.
    OwnedByTodo,
    /// An outside pull request already adopted into a todo leaves intake permanently.
    AdoptedOutside,
    /// Its head branch is in a fork.
    #[cfg(test)]
    Fork,
    /// Its author is outside the project's trusted authors.
    #[cfg(test)]
    UntrustedAuthor,
    /// A recognized automated dependency-update bot opened it.
    DependencyBot,
    /// The reviewer identity's own bot opened it.
    ReviewerBot,
    /// GitHub's answer lacks what eligibility reads.
    Unreadable,
}

/// Total 3-way classification of one open pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PullPartition {
    /// Enters automatic pull-request review.
    Trusted(Eligible),
    /// Enters staged contributor pull-request intake (when opted in).
    Outside(OutsidePull),
    /// Excluded from both automatic review and contributor intake.
    Excluded(Ineligible),
}

/// The associations GitHub reports for a trusted human author.
const TRUSTED_ASSOCIATIONS: [&str; 3] = ["OWNER", "MEMBER", "COLLABORATOR"];

/// Recognized automated dependency-update bot logins (matched by bot identity,
/// never by contributor-controlled branch names).
const DEPENDENCY_BOT_LOGINS: [&str; 6] = [
    "dependabot[bot]",
    "renovate[bot]",
    "mend-bolt[bot]",
    "pyup-bot",
    "snyk-bot",
    "greenkeeper[bot]",
];

fn is_dependency_bot(user: &Value) -> bool {
    user["type"].as_str() == Some("Bot")
        && user["login"].as_str().is_some_and(|login| {
            DEPENDENCY_BOT_LOGINS
                .iter()
                .any(|bot| bot.eq_ignore_ascii_case(login))
        })
}

/// Partitions `pull` of `repository` into `Trusted`, `Outside`, or `Excluded`.
pub(crate) fn classify(
    pull: &Value,
    repository: &str,
    identities: &ReviewIdentities,
    todo_pulls: &BTreeSet<u64>,
    adopted_pulls: &BTreeSet<u64>,
) -> PullPartition {
    let Some(number) = pull["number"].as_u64() else {
        return PullPartition::Excluded(Ineligible::Unreadable);
    };
    if pull["draft"] == Value::Bool(true) {
        return PullPartition::Excluded(Ineligible::Draft);
    }
    if todo_pulls.contains(&number) {
        return PullPartition::Excluded(Ineligible::OwnedByTodo);
    }
    if adopted_pulls.contains(&number) {
        return PullPartition::Excluded(Ineligible::AdoptedOutside);
    }

    let user = &pull["user"];
    if user["type"].as_str() == Some("Bot") {
        if identities.reviewer.matches(user) {
            return PullPartition::Excluded(Ineligible::ReviewerBot);
        }
        if is_dependency_bot(user) {
            return PullPartition::Excluded(Ineligible::DependencyBot);
        }
    }

    let Some(head_sha) = pull["head"]["sha"]
        .as_str()
        .and_then(|sha| CommitSha::parse(sha).ok())
    else {
        return PullPartition::Excluded(Ineligible::Unreadable);
    };

    // Missing `head.repo.full_name` (e.g. deleted fork) is unreadable rather
    // than silently misclassified as an inspectable fork.
    let Some(head_repo) = pull["head"]["repo"]["full_name"].as_str() else {
        return PullPartition::Excluded(Ineligible::Unreadable);
    };
    let is_fork = head_repo != repository;

    let trusted_author = match user["type"].as_str() {
        Some("Bot") => {
            if identities.trusted_bots.iter().any(|bot| bot.matches(user)) {
                Some(TrustedAuthor::Bot)
            } else {
                None
            }
        }
        Some("User") => {
            if pull["author_association"]
                .as_str()
                .is_some_and(|association| TRUSTED_ASSOCIATIONS.contains(&association))
            {
                Some(TrustedAuthor::Human)
            } else {
                None
            }
        }
        _ => return PullPartition::Excluded(Ineligible::Unreadable),
    };

    let Some(author) = trusted_author.filter(|_| !is_fork) else {
        return PullPartition::Outside(OutsidePull {
            number,
            head: head_sha,
        });
    };

    let Some(head_branch) = pull["head"]["ref"].as_str().map(str::to_owned) else {
        return PullPartition::Excluded(Ineligible::Unreadable);
    };
    let Some(base_branch) = pull["base"]["ref"].as_str().map(str::to_owned) else {
        return PullPartition::Excluded(Ineligible::Unreadable);
    };
    PullPartition::Trusted(Eligible {
        number,
        head: head_sha,
        base: pull["base"]["sha"]
            .as_str()
            .and_then(|sha| CommitSha::parse(sha).ok()),
        head_branch,
        base_branch,
        author,
    })
}

/// Whether `pull` of `repository` is reviewed automatically (legacy adapter
/// preserving exact `Ineligible` reasons for unit callers).
#[cfg(test)]
pub(crate) fn eligibility(
    pull: &Value,
    repository: &str,
    identities: &ReviewIdentities,
    todo_pulls: &BTreeSet<u64>,
) -> Result<Eligible, Ineligible> {
    match classify(pull, repository, identities, todo_pulls, &BTreeSet::new()) {
        PullPartition::Trusted(eligible) => Ok(eligible),
        PullPartition::Excluded(reason) => Err(reason),
        PullPartition::Outside(_) => {
            if pull["head"]["repo"]["full_name"].as_str() != Some(repository) {
                Err(Ineligible::Fork)
            } else {
                Err(Ineligible::UntrustedAuthor)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::github::Bot;
    use serde_json::json;

    fn bot(id: u64, login: &str) -> Bot {
        Bot {
            id,
            node_id: format!("BOT_{id}"),
            login: login.into(),
        }
    }

    fn identities() -> ReviewIdentities {
        ReviewIdentities {
            trusted_bots: vec![bot(2, "author[bot]")],
            reviewer: bot(3, "reviewer[bot]"),
            reviewer_app_id: 30,
        }
    }

    fn pull(edit: impl FnOnce(&mut Value)) -> Value {
        let mut pull = json!({
            "number": 7, "draft": false,
            "user": {"login": "dev", "id": 9, "node_id": "U_9", "type": "User"},
            "author_association": "MEMBER",
            "head": {"ref": "feature", "sha": "a".repeat(40), "repo": {"full_name": "acme/demo"}},
            "base": {"ref": "main"},
        });
        edit(&mut pull);
        pull
    }

    fn judge(pull: &Value) -> Result<Eligible, Ineligible> {
        eligibility(pull, "acme/demo", &identities(), &BTreeSet::from([8]))
    }

    #[test]
    fn a_ready_pull_request_of_a_trusted_author_from_the_repository_is_reviewed() {
        let eligible = judge(&pull(|_| {})).unwrap();
        assert_eq!(eligible.number, 7);
        assert_eq!(eligible.author, TrustedAuthor::Human);
    }

    #[test]
    fn a_draft_is_not_reviewed() {
        assert_eq!(
            judge(&pull(|p| p["draft"] = json!(true))),
            Err(Ineligible::Draft)
        );
    }

    #[test]
    fn a_todos_pull_request_is_not_reviewed() {
        assert_eq!(
            judge(&pull(|p| p["number"] = json!(8))),
            Err(Ineligible::OwnedByTodo)
        );
    }

    #[test]
    fn a_fork_enters_outside_intake_and_not_automatic_review() {
        let p = pull(|p| p["head"]["repo"]["full_name"] = json!("stranger/demo"));
        assert_eq!(judge(&p), Err(Ineligible::Fork));
        assert!(matches!(
            classify(
                &p,
                "acme/demo",
                &identities(),
                &BTreeSet::new(),
                &BTreeSet::new()
            ),
            PullPartition::Outside(OutsidePull { number: 7, .. })
        ));
    }

    #[test]
    fn an_author_outside_the_trusted_authors_enters_outside_intake() {
        let p = pull(|p| p["author_association"] = json!("CONTRIBUTOR"));
        assert_eq!(judge(&p), Err(Ineligible::UntrustedAuthor));
        assert!(matches!(
            classify(
                &p,
                "acme/demo",
                &identities(),
                &BTreeSet::new(),
                &BTreeSet::new()
            ),
            PullPartition::Outside(OutsidePull { number: 7, .. })
        ));
    }

    #[test]
    fn a_dependency_update_bot_is_excluded_even_from_a_fork() {
        let p = pull(|p| {
            p["head"]["repo"]["full_name"] = json!("stranger/demo");
            p["user"] =
                json!({"login": "renovate[bot]", "id": 99, "node_id": "BOT_99", "type": "Bot"});
            p["author_association"] = json!("NONE");
        });
        assert_eq!(
            classify(
                &p,
                "acme/demo",
                &identities(),
                &BTreeSet::new(),
                &BTreeSet::new()
            ),
            PullPartition::Excluded(Ineligible::DependencyBot)
        );
    }

    #[test]
    fn an_already_adopted_outside_pr_is_permanently_excluded() {
        let p = pull(|p| p["head"]["repo"]["full_name"] = json!("stranger/demo"));
        assert_eq!(
            classify(
                &p,
                "acme/demo",
                &identities(),
                &BTreeSet::new(),
                &BTreeSet::from([7])
            ),
            PullPartition::Excluded(Ineligible::AdoptedOutside)
        );
    }

    #[test]
    fn deleted_fork_with_null_head_repo_is_excluded_as_unreadable() {
        let p = pull(|p| p["head"]["repo"] = Value::Null);
        assert_eq!(
            classify(
                &p,
                "acme/demo",
                &identities(),
                &BTreeSet::new(),
                &BTreeSet::new()
            ),
            PullPartition::Excluded(Ineligible::Unreadable)
        );
    }

    #[test]
    fn the_reviewer_identitys_own_bot_is_excluded_even_from_a_fork() {
        let p = pull(|p| {
            p["head"]["repo"]["full_name"] = json!("stranger/demo");
            p["user"] =
                json!({"login": "reviewer[bot]", "id": 3, "node_id": "BOT_3", "type": "Bot"});
        });
        assert_eq!(
            classify(
                &p,
                "acme/demo",
                &identities(),
                &BTreeSet::new(),
                &BTreeSet::new()
            ),
            PullPartition::Excluded(Ineligible::ReviewerBot)
        );
    }

    #[test]
    fn a_configured_apps_bot_is_a_trusted_author() {
        let eligible = judge(&pull(|p| {
            p["user"] = json!({"login": "author[bot]", "id": 2, "node_id": "BOT_2", "type": "Bot"});
            p["author_association"] = json!("NONE");
        }))
        .unwrap();
        assert_eq!(eligible.author, TrustedAuthor::Bot);
    }

    #[test]
    fn an_actor_whose_type_is_neither_user_nor_bot_is_excluded() {
        let p = pull(|p| p["user"]["type"] = json!("Organization"));
        assert_eq!(
            classify(
                &p,
                "acme/demo",
                &identities(),
                &BTreeSet::new(),
                &BTreeSet::new()
            ),
            PullPartition::Excluded(Ineligible::Unreadable)
        );
    }
}
