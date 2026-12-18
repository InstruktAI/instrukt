//! Loopback GitHub App boundary tests for outside contribution operations
//! (`project/instrukt/spec/feature/work/github-apps`, Outside contribution
//! readiness):
//! - valid scoped operations succeed under the verified project App only;
//! - a missing grant withholds only the affected capability;
//! - no author or reviewer token reaches check publication;
//! - multi-page admin enumeration + configured approver verification
//!   deduplicates non-bot owners and fails closed on incomplete pagination.

use std::sync::Arc;

use instrukt_core::home::Home;
use instrukt_core::ids::CommitSha;
use instrukt_core::interfaces::OperationReadiness;
use instrukt_runner::interfaces::{
    CheckRunConclusion, CheckRunPublishRequest, CheckRunStatus, ContributionGitHub as _,
    ContributionPortError, PullState, PullStateAction,
};
use instrukt_test_support::github::{CannedResponse, FakeGitHub, PullSeed};
use instrukt_todos::work::{GitHubAccess, WorkContributionGitHub};
use jiff::Timestamp;
use serde_json::json;

const REPO: &str = "acme/demo";
const SHA_A: &str = "1111111111111111111111111111111111111111";

fn now() -> Timestamp {
    Timestamp::now()
}

struct Harness {
    _dir: tempfile::TempDir,
    github: FakeGitHub,
    port: WorkContributionGitHub,
}

fn setup_harness() -> Result<Harness, Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let user_home = dir.path().join("user");
    let instrukt_home = user_home.join(".instrukt");
    instrukt_core::fsx::create_dir_all(&instrukt_home)?;

    let github = FakeGitHub::start(|error| {
        assert!(std::thread::panicking(), "{error}");
        eprintln!("{error}");
    })?;
    github.add_repo(REPO)?;
    github.set_branch(REPO, "main", "0000000000000000000000000000000000000001")?;
    github.set_branch(REPO, "contrib-1", SHA_A)?;
    github.set_installation_permissions(
        1,
        json!({
            "contents": "read",
            "issues": "write",
            "metadata": "read",
            "pull_requests": "write",
            "checks": "write",
            "statuses": "read",
        }),
    )?;
    github.configure_at(&user_home, &instrukt_home)?;

    let home = Home::at_user_home(user_home);
    let access = Arc::new(GitHubAccess::new(home));
    let port = WorkContributionGitHub::new(access);
    Ok(Harness {
        _dir: dir,
        github,
        port,
    })
}

#[test]
fn scoped_project_app_operations_succeed_and_never_use_author_or_reviewer_tokens()
-> Result<(), Box<dyn std::error::Error>> {
    let Harness {
        _dir, github, port, ..
    } = setup_harness()?;
    let pr = github.seed_pull(
        REPO,
        PullSeed {
            title: "External fix".into(),
            head: "contrib-1".into(),
            base: "main".into(),
            login: Some("outsider".into()),
            association: Some("FIRST_TIME_CONTRIBUTOR".into()),
            fork: Some("outsider/demo".into()),
            ..Default::default()
        },
    )?;

    let readiness = port.readiness(REPO, now());
    assert!(
        readiness.operations().iter().all(|(_, op)| op.is_met()),
        "expected all 4 operations ready: {readiness:?}"
    );
    assert_eq!(readiness.project_app_id, Some(1));
    assert_eq!(
        readiness.project_bot.as_ref().map(|b| b.login.as_str()),
        Some("instruktai[bot]")
    );

    let identity = port.project_identity()?;
    assert_eq!(identity.project_app_id, 1);
    assert_eq!(identity.project_bot.login, "instruktai[bot]");
    assert!(identity.configured_bots.len() >= 3);

    // Create and then update check run strictly under the project App.
    let sha = CommitSha::parse(SHA_A)?;
    let created = port.publish_check_run(
        REPO,
        &CheckRunPublishRequest {
            existing_id: None,
            name: "instrukt/contribution-bar".into(),
            head_sha: sha.clone(),
            external_id: "bar:v1".into(),
            status: CheckRunStatus::Completed,
            conclusion: Some(CheckRunConclusion::Failure),
            title: "Contribution bar missed".into(),
            summary: "Missing required section".into(),
            text: None,
        },
        &now,
    )?;
    assert_eq!(created.app_id, Some(1));
    assert_eq!(created.app_slug.as_deref(), Some("instruktai"));
    assert_eq!(created.conclusion.as_deref(), Some("failure"));

    let updated = port.publish_check_run(
        REPO,
        &CheckRunPublishRequest {
            existing_id: Some(created.id),
            name: "instrukt/contribution-bar".into(),
            head_sha: sha.clone(),
            external_id: "bar:v2".into(),
            status: CheckRunStatus::Completed,
            conclusion: Some(CheckRunConclusion::Success),
            title: "Contribution bar passed".into(),
            summary: "All mechanical checks passed".into(),
            text: None,
        },
        &now,
    )?;
    assert_eq!(updated.id, created.id);
    assert_eq!(updated.conclusion.as_deref(), Some("success"));

    let listed = port.list_check_runs(REPO, &sha, "instrukt/contribution-bar", &now)?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, created.id);
    assert_eq!(listed[0].app_id, Some(1));

    // Notice and disposition operations succeed under the project App.
    let notice = port.post_notice(REPO, pr, "Owner assessment ready.", &now)?;
    assert!(notice.comment_id > 0);
    let comments = port.list_pr_comments(REPO, pr, &now)?;
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].author_login, "instruktai[bot]");

    let closed = port.set_pull_state(REPO, pr, PullStateAction::Close, &now)?;
    assert_eq!(closed.state, PullState::Closed);
    let reopened = port.set_pull_state(REPO, pr, PullStateAction::Reopen, &now)?;
    assert_eq!(reopened.state, PullState::Open);

    // Verify no author or reviewer App token ever touched check runs or contribution routes.
    let requests = github.requests()?;
    let check_requests: Vec<_> = requests
        .iter()
        .filter(|r| r.path.contains("/check-runs"))
        .collect();
    assert!(!check_requests.is_empty());
    for req in &check_requests {
        assert_eq!(
            req.app_login,
            Some("instruktai[bot]"),
            "check-run request must use only the project App: {req:?}"
        );
    }
    assert!(
        !requests.iter().any(|r| matches!(
            r.app_login,
            Some("instruktai-author[bot]" | "instruktai-reviewer[bot]")
        )),
        "author and reviewer Apps must never be used for outside contribution operations"
    );
    Ok(())
}

#[test]
fn missing_grant_withholds_only_the_affected_capability() -> Result<(), Box<dyn std::error::Error>>
{
    let Harness {
        _dir, github, port, ..
    } = setup_harness()?;
    let pr = github.seed_pull(
        REPO,
        PullSeed {
            title: "External fix".into(),
            head: "contrib-1".into(),
            base: "main".into(),
            login: Some("outsider".into()),
            fork: Some("outsider/demo".into()),
            ..Default::default()
        },
    )?;

    // Downgrade checks to read-only while leaving read, issues:write, and pull_requests:write granted.
    github.set_installation_permissions(
        1,
        json!({
            "contents": "read",
            "issues": "write",
            "metadata": "read",
            "pull_requests": "write",
            "checks": "read",
        }),
    )?;

    let readiness = port.readiness(REPO, now());
    assert!(readiness.read.is_met());
    let OperationReadiness::Unmet(ref check_msg) = readiness.check else {
        return Err(format!("expected check readiness Unmet, got {:?}", readiness.check).into());
    };
    insta::assert_snapshot!(
        check_msg,
        @"the project identity's App `instruktai` cannot do its part for outside contribution check runs on acme/demo: GitHub App setup incomplete: installation credential lacks required checks permission; repair github.apps and its repository installation with the configuration skill; grant its installation on acme/demo checks: write"
    );
    assert!(readiness.notice.is_met());
    assert!(readiness.disposition.is_met());

    // Check publication fails with Unready, while read, notice, and disposition keep working.
    let sha = CommitSha::parse(SHA_A)?;
    let err = port
        .publish_check_run(
            REPO,
            &CheckRunPublishRequest {
                existing_id: None,
                name: "instrukt/contribution-bar".into(),
                head_sha: sha,
                external_id: "bar:v1".into(),
                status: CheckRunStatus::Completed,
                conclusion: Some(CheckRunConclusion::Neutral),
                title: "Neutral".into(),
                summary: "Not applicable".into(),
                text: None,
            },
            &now,
        )
        .expect_err("missing checks: write must refuse check publication");
    assert!(matches!(err, ContributionPortError::Unready(_)));

    let fetched = port.fetch_pull(REPO, pr, &now)?;
    assert_eq!(fetched.number, pr);
    assert!(fetched.head_is_fork);
    let notice = port.post_notice(REPO, pr, "Notice still works.", &now)?;
    assert!(notice.comment_id > 0);
    let closed = port.set_pull_state(REPO, pr, PullStateAction::Close, &now)?;
    assert_eq!(closed.state, PullState::Closed);
    Ok(())
}

#[test]
fn owner_resolution_paginates_deduplicates_non_bots_and_fails_closed_when_incomplete()
-> Result<(), Box<dyn std::error::Error>> {
    let Harness {
        _dir, github, port, ..
    } = setup_harness()?;
    github.set_collaborator_permission(REPO, "alice", "admin")?;
    github.set_collaborator_permission(REPO, "carol", "admin")?;
    github.set_collaborator_permission(REPO, "admin-bot[bot]", "admin")?;
    github.set_collaborator_permission(REPO, "bob", "write")?;
    github.set_collaborator_permission(REPO, "reader", "read")?;
    github.set_collaborator_permission(REPO, "outsider", "none")?;
    // Force multi-page enumeration (1 admin per page across 3 admins).
    github.set_collaborators_page_size(REPO, 1)?;

    let owners = port.resolve_owners(
        REPO,
        &[
            "Bob".to_owned(),
            "ALICE".to_owned(),
            "reader".to_owned(),
            "outsider".to_owned(),
            "admin-bot[bot]".to_owned(),
        ],
        &now,
    )?;
    assert_eq!(
        owners,
        vec!["alice".to_owned(), "bob".to_owned(), "carol".to_owned()]
    );

    // If page 2 of admin enumeration fails, owner resolution fails closed and
    // never yields a partial owner set from page 1.
    github.respond_once(
        "GET",
        "page=2",
        CannedResponse {
            status: 500,
            headers: Vec::new(),
            body: json!({"message": "Internal Server Error"}),
        },
    )?;
    let err = port
        .resolve_owners(REPO, &["bob".to_owned()], &now)
        .expect_err("incomplete collaborator pagination must fail closed");
    assert!(
        matches!(err, ContributionPortError::Unavailable(_)),
        "expected transient failure on incomplete pagination, got: {err:?}"
    );
    Ok(())
}
