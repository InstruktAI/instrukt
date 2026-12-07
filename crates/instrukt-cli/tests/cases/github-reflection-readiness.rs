use crate::common::{self, TestEnv};
use instrukt_core::{
    config::BoardRef,
    github::AppError,
    home::{Home, Opening},
};
use instrukt_runner::interfaces::GitHubReadiness;
use instrukt_todos::work::GitHubAccess;

// The HTTP App fixture lives in this test target; enter the work owner's
// existing public readiness interface without a repo, runner or installation.
fn reflection_fixture() -> (TestEnv, GitHubAccess, common::github::FakeGitHub) {
    let env = TestEnv::new();
    let github = env.with_fake_github();
    github.add_repo("fixture/project");
    let home = Home::at_user_home(env.home().to_path_buf()).opened(Opening::Diagnostic);
    (env, GitHubAccess::new(home), github)
}

#[test]
fn github_readiness_checks_account_discovery_without_creating_a_board_in_an_empty_repository()
-> anyhow::Result<()> {
    let (_env, access, github) = reflection_fixture();
    access.reflection_ready("fixture/project", None, jiff::Timestamp::now())?;
    assert!(github.issues("fixture/project").is_empty());
    assert!(github.project_numbers("fixture").is_empty());
    Ok(())
}

#[test]
fn github_readiness_refuses_missing_account_board_permissions() -> anyhow::Result<()> {
    let (_env, access, github) = reflection_fixture();
    github.respond_once("GET", "/repos/fixture/project/installation", common::github::CannedResponse {
        status: 200, headers: vec![], body: serde_json::json!({"id":1,"app_id":1,"permissions":{"issues":"write","contents":"read","pull_requests":"read"}})
    });
    let error = access
        .reflection_ready("fixture/project", None, jiff::Timestamp::now())
        .err()
        .ok_or_else(|| {
            anyhow::anyhow!("readiness incorrectly accepted the unavailable prerequisite")
        })?;
    assert!(matches!(error, AppError::Setup(_)));
    insta::assert_snapshot!(error.to_string(), @"GitHub App setup incomplete: installation credential lacks required organization_projects permission; repair github.apps and its repository installation with the configuration skill");
    Ok(())
}

#[test]
fn github_readiness_refuses_disabled_repository_issues() -> anyhow::Result<()> {
    let (_env, access, github) = reflection_fixture();
    github.respond_once(
        "GET",
        "/repos/fixture/project",
        common::github::CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({"has_issues":false}),
        },
    );
    let error = access
        .reflection_ready("fixture/project", None, jiff::Timestamp::now())
        .err()
        .ok_or_else(|| {
            anyhow::anyhow!("readiness incorrectly accepted the unavailable prerequisite")
        })?;
    assert!(matches!(error, AppError::Setup(_)));
    insta::assert_snapshot!(error.to_string(), @"GitHub App setup incomplete: repository issues are disabled; repair github.apps and its repository installation with the configuration skill");
    Ok(())
}

#[test]
fn github_readiness_reports_an_unavailable_configured_board_without_replacing_it()
-> anyhow::Result<()> {
    let (_env, access, github) = reflection_fixture();
    let error = access
        .reflection_ready(
            "fixture/project",
            BoardRef::parse("fixture/99").as_ref(),
            jiff::Timestamp::now(),
        )
        .err()
        .ok_or_else(|| {
            anyhow::anyhow!("readiness incorrectly accepted the unavailable prerequisite")
        })?;
    assert!(matches!(error, AppError::Setup(_)));
    insta::assert_snapshot!(error.to_string(), @"GitHub App setup incomplete: GitHub's answer to project cockpit is not readable: configured board or its fields are unavailable; repair github.apps and its repository installation with the configuration skill");
    assert!(github.project_numbers("fixture").is_empty());
    Ok(())
}

#[test]
fn github_readiness_reports_unavailable_account_discovery() -> anyhow::Result<()> {
    let (_env, access, github) = reflection_fixture();
    github.set_project_discovery_available(false);
    let error = access
        .reflection_ready("fixture/project", None, jiff::Timestamp::now())
        .err()
        .ok_or_else(|| {
            anyhow::anyhow!("readiness incorrectly accepted the unavailable prerequisite")
        })?;
    assert!(matches!(error, AppError::Setup(_)));
    insta::assert_snapshot!(error.to_string(), @"GitHub App setup incomplete: GitHub answered POST /graphql with 200: project discovery is unavailable; repair github.apps and its repository installation with the configuration skill");
    assert!(github.issues("fixture/project").is_empty());
    assert!(github.project_numbers("fixture").is_empty());
    Ok(())
}

#[test]
fn github_readiness_checks_older_issue_artifacts_after_a_full_page_of_pull_requests()
-> anyhow::Result<()> {
    let (_env, access, github) = reflection_fixture();
    let issue = github.seed_issue("fixture/project", common::github::IssueSeed::default());
    for index in 0..100 {
        github.seed_pull_request(
            "fixture/project",
            common::github::IssueSeed {
                title: format!("Newer pull request {index}"),
                ..Default::default()
            },
        );
    }
    let issues = github.issues("fixture/project");
    let artifacts = github.artifacts("fixture/project", issue);
    github.respond_once(
        "GET",
        &format!("/repos/fixture/project/issues/{issue}/artifacts"),
        common::github::CannedResponse {
            status: 404,
            headers: vec![],
            body: serde_json::json!({"message":"Not Found"}),
        },
    );
    let error = access
        .reflection_ready("fixture/project", None, jiff::Timestamp::now())
        .err()
        .ok_or_else(|| {
            anyhow::anyhow!("readiness incorrectly accepted the unavailable prerequisite")
        })?;
    assert!(matches!(error, AppError::Setup(_)));
    insta::assert_snapshot!(error.to_string(), @"GitHub App setup incomplete: GitHub has no /issues/1/artifacts; repair github.apps and its repository installation with the configuration skill");
    assert_eq!(github.issues("fixture/project"), issues);
    assert_eq!(github.artifacts("fixture/project", issue), artifacts);
    Ok(())
}
