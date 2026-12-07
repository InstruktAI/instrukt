//! App credentials and bot recovery through the real CLI and local GitHub API.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test assertions")]
use crate::common;
use crate::fixtures::work::REPOSITORY;

// spec: project/instrukt/spec/feature/work/github-apps UC-GA1
#[test]
fn native_pull_author_reviewer_and_project_maintenance_use_distinct_apps() {
    use crate::fixtures::workflow::Crew;
    let crew = Crew::new();
    let project = &crew.project;
    common::agent_profiles(
        &project.env,
        "roles: {todo-lead: {class: agent, can: [all], github_app: author}, todo-orchestrator: {github_app: author}, builder: {github_app: author}, build-reviewer: {github_app: reviewer}}",
    );
    let workspace = crew.prepare_for_build(
        "app-record",
        "Implement app attribution.",
        "Record the work under its assigned identity.",
        "Implement the change.",
    );
    let worker = crew.worker("app-record", "builder", Some("crew/procedure/build"));
    std::fs::write(workspace.join("change.txt"), "implementation").unwrap();
    project.env.git(&workspace, ["add", "change.txt"]);
    project
        .env
        .git(&workspace, ["commit", "-qm", "Implement change"]);
    let built = project.env.git(&workspace, ["rev-parse", "HEAD"]);
    project
        .env
        .instrukt(&workspace)
        .env(
            "T3CODE_THREAD_ID",
            worker["session"]
                .as_str()
                .unwrap()
                .strip_prefix("t3:")
                .unwrap(),
        )
        .args(["todo", "stamp", "app-record", "--build-complete"])
        .assert()
        .success();
    assert_eq!(worker["branch"].as_str(), Some("app-record/work"));
    project
        .github
        .set_branch(REPOSITORY, "app-record/work", &built);
    crew.write("app-record", "review-findings", "No findings.");
    let reviewer = crew.worker(
        "app-record",
        "build-reviewer",
        Some("crew/procedure/review-build"),
    );
    project
        .env
        .instrukt(std::path::Path::new(reviewer["worktree"].as_str().unwrap()))
        .env(
            "T3CODE_THREAD_ID",
            reviewer["session"]
                .as_str()
                .unwrap()
                .strip_prefix("t3:")
                .unwrap(),
        )
        .args([
            "todo",
            "stamp",
            "app-record",
            "--verdict",
            "approve",
            "--phase",
            "build_review",
        ])
        .assert()
        .success();
    project.tick();
    let pulls = project.github.pulls(REPOSITORY);
    assert_eq!(pulls.len(), 1);
    let reviews = project
        .github
        .reviews(REPOSITORY, pulls[0]["number"].as_u64().unwrap());
    assert_eq!(reviews.len(), 1);
    let issue = project
        .github
        .issues(REPOSITORY)
        .into_iter()
        .find(|issue| issue.get("pull_request").is_none())
        .unwrap();
    assert!(
        project
            .github
            .project_items("acme", 1)
            .iter()
            .any(|(node, _)| Some(node.as_str()) == issue["node_id"].as_str())
    );
    let requests = project.github.requests();
    let issue_writes: Vec<_> = requests
        .iter()
        .filter(|request| request.method != "GET" && request.path.contains("/issues"))
        .collect();
    assert!(!issue_writes.is_empty());
    assert!(
        issue_writes
            .iter()
            .all(|request| request.app_login == issue["user"]["login"].as_str())
    );
    let board_writes: Vec<_> = requests
        .iter()
        .filter(|request| {
            request.path == "/graphql"
                && request.body.contains("mutation")
                && request.body.contains("ProjectV2")
        })
        .collect();
    assert!(!board_writes.is_empty());
    assert!(
        board_writes
            .iter()
            .all(|request| request.app_login == issue["user"]["login"].as_str())
    );
    insta::assert_json_snapshot!(
        "distinct-github-app-authors",
        serde_json::json!({
            "pull_author": pulls[0]["user"],
            "reviewer": reviews[0]["user"],
            "review_state": reviews[0]["state"],
            "issue_author": issue["user"],
            "board_actor": board_writes[0].app_login,
        })
    );
}

// spec: project/instrukt/spec/feature/repository/attributed-commit UC-RC1
#[test]
fn a_configured_bot_role_commits_in_a_local_repository_without_installation_access() {
    let env = common::TestEnv::new();
    let github = common::github::FakeGitHub::start();
    github.configure(&env);
    let config = env.instrukt_home().join("instrukt.yaml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(config, format!("{text}runner: {{runtime: t3}}\n")).unwrap();
    common::agent_profiles(
        &env,
        "roles: {local-author: {class: agent, can: [all], github_app: author}}",
    );
    let repo = env.git_repo("local-only");
    repo.write("README.md", "Local repository.\n");
    repo.commit("initial local state");
    repo.git(["switch", "-c", "local-work"]);
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
    db.write::<_,instrukt_core::state_db::StateDbError>(|tx|{
        tx.execute("INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('local','sdlc/procedure/local','platform',1,'local',?1,?2,'{}','t3:local-author')",instrukt_core::state_db::rusqlite::params![repo.path().to_string_lossy(),r#"{"role":"local-author"}"#]).unwrap(); Ok(())
    }).unwrap();
    drop(db);
    // Local attribution has no repository-installation credential dependency.
    std::fs::remove_file(env.instrukt_home().join("secrets.env")).unwrap();
    repo.write("change.md", "Local work.\n");
    repo.git(["add", "change.md"]);
    env.instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "local-author")
        .args(["repo", "commit", "--message", "record local work"])
        .assert()
        .success();
    insta::assert_snapshot!(
        "local-bot-commit",
        repo.git(["log", "-1", "--format=%an <%ae>"])
    );
    assert!(github.requests().is_empty());
}

// spec: project/instrukt/spec/feature/work/github-apps UC-GA3
#[test]
fn an_automatic_review_verdict_reaches_the_pull_request_and_its_exact_commit() {
    use crate::fixtures::reviewed::{REPOSITORY, Reviewed};
    let project = Reviewed::opted_in();
    let head = project.push("feature", "one.txt");
    let pull = project.open("feature", false);
    project.tick();
    project
        .record_at(
            &project.rt.native_id("s1"),
            &head,
            "needs_work",
            Some("2026-11-24T12:00:00Z"),
        )
        .success();

    project.tick();
    // Second tick observes the post-publish GitHub state and caches its ETags without reposting.
    project.tick();
    let before_unchanged = project.github.requests().len();
    project.tick();
    let unchanged_requests = &project.github.requests()[before_unchanged..];
    assert!(
        unchanged_requests
            .iter()
            .any(|req| req.method == "GET" && req.path.ends_with("/pulls") && req.status == 304),
        "unchanged PR listing reuses ETag (304): {unchanged_requests:?}"
    );
    assert!(
        unchanged_requests.iter().any(|req| req.method == "GET"
            && req.path.ends_with(&format!("/commits/{head}/statuses"))
            && req.status == 304),
        "unchanged commit statuses read reuses ETag (304): {unchanged_requests:?}"
    );
    assert!(
        unchanged_requests.iter().any(|req| req.method == "GET"
            && req.path.ends_with(&format!("/pulls/{pull}/reviews"))
            && req.status == 304),
        "unchanged PR reviews read reuses ETag (304): {unchanged_requests:?}"
    );
    let later = project.push("feature", "two.txt");
    project.tick();

    let reviewer = |actor: &serde_json::Value| actor["login"] == "instruktai-reviewer[bot]";
    let published = serde_json::json!({
        "pull_request_reviews": project
            .github
            .reviews(REPOSITORY, pull)
            .iter()
            .filter(|review| reviewer(&review["user"]))
            .map(|review| serde_json::json!({
                "state": review["state"],
                "commit": review["commit_id"],
                "body": review["body"],
            }))
            .collect::<Vec<_>>(),
        "reviewed_commit_statuses": project
            .github
            .statuses(REPOSITORY, &head)
            .iter()
            .filter(|status| reviewer(&status["creator"]))
            .map(|status| serde_json::json!({
                "context": status["context"],
                "state": status["state"],
                "description": status["description"],
                "target_url": status["target_url"],
            }))
            .collect::<Vec<_>>(),
        "later_head_statuses": project
            .github
            .statuses(REPOSITORY, &later)
            .iter()
            .filter(|status| reviewer(&status["creator"]))
            .count(),
    });
    insta::assert_snapshot!(
        "automatic-review-verdict-on-github",
        serde_json::to_string_pretty(&published)
            .unwrap()
            .replace(&head, "<reviewed-head>")
    );
}
