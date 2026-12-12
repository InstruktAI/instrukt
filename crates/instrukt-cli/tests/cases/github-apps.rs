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
        .set_branch(REPOSITORY, "app-record/work", &built)
        .unwrap();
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
    let pulls = project.github.pulls(REPOSITORY).unwrap();
    assert_eq!(pulls.len(), 1);
    let reviews = project
        .github
        .reviews(REPOSITORY, pulls[0]["number"].as_u64().unwrap())
        .unwrap();
    assert_eq!(reviews.len(), 1);
    let issue = project
        .github
        .issues(REPOSITORY)
        .unwrap()
        .into_iter()
        .find(|issue| issue.get("pull_request").is_none())
        .unwrap();
    assert!(
        project
            .github
            .project_items("acme", 1)
            .unwrap()
            .iter()
            .any(|(node, _)| Some(node.as_str()) == issue["node_id"].as_str())
    );
    let requests = project.github.requests().unwrap();
    let issue_writes: Vec<_> = requests
        .iter()
        .filter(|request| {
            request.method != "GET"
                && request
                    .repository_path(REPOSITORY)
                    .is_some_and(|path| path.first() == Some(&"issues"))
        })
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
            request.path == "/graphql" && request.method == "POST" && request.project_mutation()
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

// spec: project/instrukt/spec/feature/work/github-apps UC-GA3
#[test]
fn an_automatic_review_verdict_reaches_the_pull_request_and_its_exact_commit() {
    use crate::fixtures::reviewed::{REPOSITORY, Reviewed};
    let mut project = Reviewed::opted_in();
    let head = project.push("feature", "one.txt");
    let pull = project.open("feature", false);
    let t0: jiff::Timestamp = "2030-04-01T12:00:00Z".parse().unwrap();
    project.tick_at(t0);
    project
        .record_at(
            &project.rt.native_id("s1"),
            &head,
            "needs_work",
            Some("2026-11-24T12:00:00Z"),
        )
        .success();

    // Tick between sweeps (+2m): publishes review + linked status without reading first.
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));
    // First sweep after publish (+31m): populates conditional ETags for statuses & PR reviews without reposting.
    let sweep_1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(sweep_1);
    let before_unchanged = project.github.requests().unwrap().len();
    // Next sweep (+62m): conditional GETs all return 304 Not Modified.
    let sweep_2 = sweep_1 + jiff::SignedDuration::from_mins(31);
    project.tick_at(sweep_2);
    let unchanged_requests = &project.github.requests().unwrap()[before_unchanged..];
    assert!(
        unchanged_requests.iter().any(|req| req.method == "GET"
            && req.path == format!("/repos/{REPOSITORY}/pulls")
            && req.status == 304),
        "unchanged PR listing reuses ETag (304): {unchanged_requests:?}"
    );
    assert!(
        unchanged_requests.iter().any(|req| req.method == "GET"
            && req.path == format!("/repos/{REPOSITORY}/commits/{head}/statuses")
            && req.status == 304),
        "unchanged commit statuses read reuses ETag (304): {unchanged_requests:?}"
    );
    assert!(
        unchanged_requests.iter().any(|req| req.method == "GET"
            && req.path == format!("/repos/{REPOSITORY}/pulls/{pull}/reviews")
            && req.status == 304),
        "unchanged PR reviews read reuses ETag (304): {unchanged_requests:?}"
    );
    let later = project.push("feature", "two.txt");
    project.tick_at(sweep_2 + jiff::SignedDuration::from_mins(31));

    let reviewer = |actor: &serde_json::Value| actor["login"] == "instruktai-reviewer[bot]";
    let published = serde_json::json!({
        "pull_request_reviews": project
            .github
            .reviews(REPOSITORY, pull).unwrap()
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
            .statuses(REPOSITORY, &head).unwrap()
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
            .statuses(REPOSITORY, &later).unwrap()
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

#[test]
fn unrecorded_destination_reads_conditionally_before_writing() {
    use crate::fixtures::reviewed::{REPOSITORY, Reviewed};

    let mut project = Reviewed::opted_in();
    let head = project.push("feature", "one.txt");
    let pull = project.open("feature", false);
    let t0: jiff::Timestamp = "2030-04-02T12:00:00Z".parse().unwrap();
    project.tick_at(t0);
    let reviewer = project.rt.native_id("s1");

    // Brand-new local verdict has no `review_publications` record yet, so
    // publication reads each destination conditionally before posting to
    // prevent duplicate writes after an unknown prior outcome (`github-apps`,
    // Verdict publication).
    project
        .record_at(&reviewer, &head, "needs_work", Some("2030-04-02T12:01:00Z"))
        .success();
    let before = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));
    let reqs = &project.github.requests().unwrap()[before..];
    assert_eq!(
        reqs.iter()
            .filter(|r| r.method == "GET"
                && r.path == format!("/repos/{REPOSITORY}/pulls/{pull}/reviews"))
            .count(),
        1,
        "unrecorded pull-review destination must perform 1 conditional GET before POST: {reqs:?}"
    );
    assert_eq!(
        reqs.iter()
            .filter(|r| r.method == "GET"
                && r.path == format!("/repos/{REPOSITORY}/commits/{head}/statuses"))
            .count(),
        1,
        "unrecorded status destination must perform 1 conditional GET before POST: {reqs:?}"
    );
    let reviews = project.github.reviews(REPOSITORY, pull).unwrap();
    assert_eq!(reviews.len(), 1);
    let review_url = reviews[0]["html_url"].as_str().unwrap().to_owned();
    let statuses = project.github.statuses(REPOSITORY, &head).unwrap();
    assert_eq!(statuses[0]["state"].as_str(), Some("failure"));
    assert_eq!(
        statuses[0]["target_url"].as_str(),
        Some(review_url.as_str())
    );
}

#[test]
fn revised_verdict_publishes_directly_without_reading_statuses_or_reviews_first() {
    use crate::fixtures::reviewed::{REPOSITORY, Reviewed};

    let mut project = Reviewed::opted_in();
    let head = project.push("feature", "one.txt");
    let pull = project.open("feature", false);
    let t0: jiff::Timestamp = "2030-04-02T12:00:00Z".parse().unwrap();
    project.tick_at(t0);
    let reviewer = project.rt.native_id("s1");

    // First publication establishes the `review_publications` record.
    project
        .record_at(&reviewer, &head, "needs_work", Some("2030-04-02T12:01:00Z"))
        .success();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));
    assert_eq!(project.github.reviews(REPOSITORY, pull).unwrap().len(), 1);

    // Revising the verdict writes the new review + linked status directly with
    // ZERO prior GET /statuses or GET /reviews calls.
    project
        .record_at(&reviewer, &head, "approve", Some("2030-04-02T12:03:00Z"))
        .success();
    let before_rev = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(4));
    let rev_reqs = &project.github.requests().unwrap()[before_rev..];
    assert_eq!(
        rev_reqs
            .iter()
            .filter(|r| r.method == "GET"
                && (r.path == format!("/repos/{REPOSITORY}/commits/{head}/statuses")
                    || r.path == format!("/repos/{REPOSITORY}/pulls/{pull}/reviews")))
            .count(),
        0,
        "revised verdict must write new review and status without reading first: {rev_reqs:?}"
    );
    let reviews_after = project.github.reviews(REPOSITORY, pull).unwrap();
    assert_eq!(reviews_after.len(), 2);
    let new_review_url = reviews_after[1]["html_url"].as_str().unwrap().to_owned();
    let statuses_after = project.github.statuses(REPOSITORY, &head).unwrap();
    assert_eq!(statuses_after[0]["state"].as_str(), Some("success"));
    assert_eq!(
        statuses_after[0]["target_url"].as_str(),
        Some(new_review_url.as_str())
    );
}

#[test]
fn candidate_derived_approval_and_gate_hold_status_use_review_publications_without_rereads() {
    use crate::fixtures::reviewed::Reviewed;

    let mut project = Reviewed::opted_in();
    // Create a feature commit approved on its PR, then push the exact same commit
    // (or a fast-forward integration candidate containing it) to `origin/integrate`.
    let head = project.push("feature", "one.txt");
    let _pull = project.open("feature", false);
    let t0: jiff::Timestamp = "2030-04-03T12:00:00Z".parse().unwrap();
    project.tick_at(t0);
    let reviewer = project.rt.native_id("s1");
    project
        .record_at(&reviewer, &head, "approve", Some("2030-04-03T12:01:00Z"))
        .success();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));

    // Push a candidate merge commit on `origin/integrate` whose only non-canonical
    // commit is the approved `head`, so candidate coverage records a derived approval.
    project
        .repo
        .git(["checkout", "--quiet", "-b", "integrate", "main"]);
    project.repo.git([
        "merge",
        "--quiet",
        "--no-ff",
        "origin/feature",
        "-m",
        "integrate feature",
    ]);
    let candidate = project.repo.head();
    project.repo.git(["push", "--quiet", "origin", "integrate"]);
    project.repo.git(["checkout", "--quiet", "main"]);

    // Tick between sweeps (+4m): candidate is new in git -> derives approval and writes
    // status without prior GET /statuses on candidate, persisting review_publications.
    let before_derive = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(4));
    let derive_reqs = &project.github.requests().unwrap()[before_derive..];
    assert!(
        derive_reqs
            .iter()
            .any(|r| r.method == "POST"
                && r.path == format!("/repos/{REPOSITORY}/statuses/{candidate}")),
        "derived approval must POST candidate status: {derive_reqs:?}"
    );

    // Next tick between sweeps (+6m): `status_shows` settles directly from
    // `review_publications` with ZERO GET /statuses/{candidate} reads.
    let before_settled = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(6));
    let settled_reqs = &project.github.requests().unwrap()[before_settled..];
    assert_eq!(
        settled_reqs
            .iter()
            .filter(
                |r| r.path == format!("/repos/{REPOSITORY}/commits/{candidate}/statuses")
                    || r.path == format!("/repos/{REPOSITORY}/statuses/{candidate}")
            )
            .count(),
        0,
        "settled candidate derived approval must make 0 status reads/writes between sweeps: {settled_reqs:?}"
    );

    // Now revise the feature commit's verdict to `needs_work` -> candidate gets
    // gate hold (`revised_changes_requested`) and writes failure status directly
    // WITHOUT reading /statuses first!
    project
        .record_at(&reviewer, &head, "needs_work", Some("2030-04-03T12:07:00Z"))
        .success();
    let before_hold = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(8));
    let hold_reqs = &project.github.requests().unwrap()[before_hold..];
    assert_eq!(
        hold_reqs
            .iter()
            .filter(|r| r.method == "GET"
                && r.path == format!("/repos/{REPOSITORY}/commits/{candidate}/statuses"))
            .count(),
        0,
        "candidate gate-hold status must POST without reading /statuses first: {hold_reqs:?}"
    );
    assert!(
        hold_reqs
            .iter()
            .any(|r| r.method == "POST"
                && r.path == format!("/repos/{REPOSITORY}/statuses/{candidate}")),
        "candidate gate-hold status must POST failure status: {hold_reqs:?}"
    );

    // Repeating tick between sweeps (+10m): recorded gate-hold status already matches
    // in review_publications -> 0 GETs and 0 POSTs on candidate status.
    let before_hold_idle = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(10));
    let hold_idle_reqs = &project.github.requests().unwrap()[before_hold_idle..];
    assert_eq!(
        hold_idle_reqs
            .iter()
            .filter(
                |r| r.path == format!("/repos/{REPOSITORY}/commits/{candidate}/statuses")
                    || r.path == format!("/repos/{REPOSITORY}/statuses/{candidate}")
            )
            .count(),
        0,
        "already-recorded gate-hold status must make 0 status reads/writes between sweeps: {hold_idle_reqs:?}"
    );
}

#[test]
fn foreign_status_drift_republishes_on_sweep_including_review_url_drift() {
    use crate::fixtures::reviewed::{REPOSITORY, Reviewed};

    let mut project = Reviewed::opted_in();
    let head = project.push("feature", "one.txt");
    let pull = project.open("feature", false);
    let t0: jiff::Timestamp = "2030-04-04T12:00:00Z".parse().unwrap();
    project.tick_at(t0);
    let reviewer = project.rt.native_id("s1");
    project
        .record_at(&reviewer, &head, "approve", Some("2030-04-04T12:01:00Z"))
        .success();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));
    let original_url = project.github.reviews(REPOSITORY, pull).unwrap()[0]["html_url"]
        .as_str()
        .unwrap()
        .to_owned();

    // Simulate external drift: reviewer bot's status on GitHub is overwritten
    // with a stale/missing target_url (no link to the review).
    project
        .github
        .set_review_status_with_creator(
            REPOSITORY,
            &head,
            common::github::StatusState::Success,
            "instruktai-reviewer[bot]",
            "drifted description",
            None,
        )
        .unwrap();

    // On next sweep (+31m): conditional read detects the drift and republishes
    // the exact status with target_url restored.
    let before_sweep = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(31));
    let sweep_reqs = &project.github.requests().unwrap()[before_sweep..];
    assert!(
        sweep_reqs
            .iter()
            .any(|r| r.method == "POST" && r.path == format!("/repos/{REPOSITORY}/statuses/{head}")),
        "sweep must detect drifted status and republish: {sweep_reqs:?}"
    );
    let newest = &project.github.statuses(REPOSITORY, &head).unwrap()[0];
    assert_eq!(newest["target_url"].as_str(), Some(original_url.as_str()));
}

#[test]
fn cold_computer_recognises_bot_published_verdict_on_sweep() {
    use crate::fixtures::reviewed::{REPOSITORY, Reviewed};

    let mut project = Reviewed::opted_in();
    let head = project.push("feature", "one.txt");
    let pull = project.open("feature", false);
    let t0: jiff::Timestamp = "2030-04-05T12:00:00Z".parse().unwrap();

    // First, publish a real bot-authored approving verdict on GitHub so the PR
    // review carries the verified reviewer App's exact bot identity.
    project.tick_at(t0);
    assert_eq!(project.rt.started_count(), 1);
    let reviewer = project.rt.native_id("s1");
    project
        .record_at(&reviewer, &head, "approve", Some("2030-04-05T12:01:00Z"))
        .success();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));
    assert!(
        project
            .github
            .statuses(REPOSITORY, &head)
            .unwrap()
            .iter()
            .any(|s| s["context"] == "instrukt/review" && s["state"] == "success")
    );

    // A genuinely separate second computer (`cold_env` + `cold_rt`) shares the
    // same GitHub repository and origin remote, holding zero local review evidence.
    let mut cold_env = common::TestEnv::new();
    let cold_rt = crate::fixtures::runtime::FakeRuntime::new(&cold_env, "rt", false);
    crate::fixtures::runtime::global_layer_with(&cold_env, "", &[&cold_rt], "ticks: off\n");
    cold_env.configure_github(&project.github);
    cold_env.set_env("GITHUB_TOKEN", "test-token");
    let origin_url = project
        .repo
        .git(["remote", "get-url", "origin"])
        .trim()
        .to_owned();
    let cold_checkout = cold_env.path("demo");
    cold_env.git(
        &cold_env.path(""),
        [
            "clone",
            "--quiet",
            &origin_url,
            cold_checkout.to_str().unwrap(),
        ],
    );
    cold_env.run(&cold_checkout, ["sync"]).success();

    let run_cold_tick = |env: &mut common::TestEnv, at: jiff::Timestamp| {
        env.set_env("INSTRUKT_NOW", &at.to_string());
        env.run(env.home(), ["tick"]).success();
        env.remove_env("INSTRUKT_NOW");
    };

    // On initial sweep (+31m): the cold computer reads GitHub, recognises the
    // bot-published verdict, and starts NO second review session.
    let reqs_before_sweep = project.github.requests().unwrap().len();
    run_cold_tick(&mut cold_env, t0 + jiff::SignedDuration::from_mins(31));
    let sweep_reqs = &project.github.requests().unwrap()[reqs_before_sweep..];
    assert!(
        sweep_reqs.iter().any(|r| r.method == "GET"
            && (r.path == format!("/repos/{REPOSITORY}/commits/{head}/statuses")
                || r.path == format!("/repos/{REPOSITORY}/pulls/{pull}/reviews"))),
        "initial cold sweep must read GitHub status/reviews to recognise bot verdict: {sweep_reqs:?}"
    );
    assert_eq!(
        cold_rt.started_count(),
        0,
        "cold computer must recognise existing bot verdict and start no new review"
    );

    // On the next idle round between sweeps (+36m): the head stays unasked for
    // review from cached validators with ZERO GitHub requests.
    let reqs_before_idle = project.github.requests().unwrap().len();
    run_cold_tick(&mut cold_env, t0 + jiff::SignedDuration::from_mins(36));
    assert_eq!(
        cold_rt.started_count(),
        0,
        "recognised verdict must stay unasked for review on idle rounds between sweeps"
    );
    assert_eq!(
        project.github.requests().unwrap().len(),
        reqs_before_idle,
        "idle round after cold recognition must make 0 GitHub requests"
    );
}

#[test]
fn unknown_outcome_accepted_review_revision_reuses_accepted_write_without_duplicate() {
    use crate::common::github::CannedResponse;
    use crate::fixtures::reviewed::Reviewed;

    let mut project = Reviewed::opted_in();
    let head = project.push("feature", "one.txt");
    let pull = project.open("feature", false);
    let t0: jiff::Timestamp = "2030-04-06T12:00:00Z".parse().unwrap();

    // Publish initial approving verdict so `review_publications` records it.
    project.tick_at(t0);
    let reviewer = project.rt.native_id("s1");
    project
        .record_at(&reviewer, &head, "approve", Some("2030-04-06T12:01:00Z"))
        .success();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));
    assert_eq!(project.github.reviews(REPOSITORY, pull).unwrap().len(), 1);

    // Revise verdict to `needs_work`; GitHub accepts the POST review but answers
    // 502 (unknown-outcome write failure), invalidating the prior row.
    project
        .record_at(&reviewer, &head, "needs_work", Some("2030-04-06T12:03:00Z"))
        .success();
    project
        .github
        .accept_then_respond_once(
            "POST",
            &format!("/repos/{REPOSITORY}/pulls/{pull}/reviews"),
            CannedResponse {
                status: 502,
                headers: vec![],
                body: serde_json::json!({"message": "Bad Gateway"}),
            },
        )
        .unwrap();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(4));
    assert_eq!(
        project.github.reviews(REPOSITORY, pull).unwrap().len(),
        2,
        "GitHub must have accepted the revised review before returning 502"
    );

    // Next round between sweeps (+6m, no sweep, no notice): reads reviews
    // conditionally, recognises the already-accepted revision, posts ZERO
    // duplicate reviews, and links the commit status to the accepted review.
    let reqs_before = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(6));
    let retry_reqs = &project.github.requests().unwrap()[reqs_before..];
    assert!(
        retry_reqs
            .iter()
            .any(|r| r.method == "GET"
                && r.path == format!("/repos/{REPOSITORY}/pulls/{pull}/reviews")),
        "retry after unknown-outcome review write must GET reviews conditionally: {retry_reqs:?}"
    );
    assert_eq!(
        retry_reqs
            .iter()
            .filter(|r| r.method == "POST"
                && r.path == format!("/repos/{REPOSITORY}/pulls/{pull}/reviews"))
            .count(),
        0,
        "retry must recognise accepted review and POST zero duplicates: {retry_reqs:?}"
    );
    assert_eq!(
        project.github.reviews(REPOSITORY, pull).unwrap().len(),
        2,
        "accepted review must not be duplicated on retry"
    );
    let newest_status = &project.github.statuses(REPOSITORY, &head).unwrap()[0];
    assert_eq!(newest_status["state"].as_str(), Some("failure"));
}

#[test]
fn unknown_outcome_accepted_status_revision_reuses_accepted_write_without_duplicate() {
    use crate::common::github::CannedResponse;
    use crate::fixtures::reviewed::Reviewed;

    let mut project = Reviewed::opted_in();
    let head = project.push("feature", "one.txt");
    let pull = project.open("feature", false);
    let t0: jiff::Timestamp = "2030-04-06T13:00:00Z".parse().unwrap();

    // Publish initial approving verdict so both review and status are recorded.
    project.tick_at(t0);
    let reviewer = project.rt.native_id("s1");
    project
        .record_at(&reviewer, &head, "approve", Some("2030-04-06T13:01:00Z"))
        .success();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));
    assert_eq!(project.github.statuses(REPOSITORY, &head).unwrap().len(), 1);

    // Revise verdict to `needs_work`; PR review POST succeeds, then GitHub
    // accepts the status POST while returning 502 (unknown outcome).
    project
        .record_at(&reviewer, &head, "needs_work", Some("2030-04-06T13:03:00Z"))
        .success();
    project
        .github
        .accept_then_respond_once(
            "POST",
            &format!("/repos/{REPOSITORY}/statuses/{head}"),
            CannedResponse {
                status: 502,
                headers: vec![],
                body: serde_json::json!({"message": "Bad Gateway"}),
            },
        )
        .unwrap();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(4));
    assert_eq!(project.github.reviews(REPOSITORY, pull).unwrap().len(), 2);
    assert_eq!(
        project.github.statuses(REPOSITORY, &head).unwrap().len(),
        2,
        "GitHub must have accepted the revised status before returning 502"
    );

    // Next round between sweeps (+6m, no sweep, no notice): reads statuses
    // conditionally, recognises the already-accepted status, and posts ZERO
    // duplicate statuses.
    let reqs_before = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(6));
    let retry_reqs = &project.github.requests().unwrap()[reqs_before..];
    assert!(
        retry_reqs.iter().any(|r| r.method == "GET"
            && r.path == format!("/repos/{REPOSITORY}/commits/{head}/statuses")),
        "retry after unknown-outcome status write must GET statuses conditionally: {retry_reqs:?}"
    );
    assert_eq!(
        retry_reqs
            .iter()
            .filter(
                |r| r.method == "POST" && r.path == format!("/repos/{REPOSITORY}/statuses/{head}")
            )
            .count(),
        0,
        "retry must recognise accepted status and POST zero duplicates: {retry_reqs:?}"
    );
    assert_eq!(
        project.github.statuses(REPOSITORY, &head).unwrap().len(),
        2,
        "accepted status must not be duplicated on retry"
    );
}

#[test]
fn known_refused_review_revision_preserves_record_and_retries_without_reading() {
    use crate::common::github::CannedResponse;
    use crate::fixtures::reviewed::Reviewed;

    let mut project = Reviewed::opted_in();
    let head = project.push("feature", "one.txt");
    let pull = project.open("feature", false);
    let t0: jiff::Timestamp = "2030-04-06T14:00:00Z".parse().unwrap();

    // Publish initial approving verdict so `review_publications` records it.
    project.tick_at(t0);
    let reviewer = project.rt.native_id("s1");
    project
        .record_at(&reviewer, &head, "approve", Some("2030-04-06T14:01:00Z"))
        .success();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));
    assert_eq!(project.github.reviews(REPOSITORY, pull).unwrap().len(), 1);

    // Revise verdict to `needs_work`, but fail the POST with 401 (known
    // refused — GitHub did not apply the write).
    project
        .record_at(&reviewer, &head, "needs_work", Some("2030-04-06T14:03:00Z"))
        .success();
    project
        .github
        .respond_once(
            "POST",
            &format!("/repos/{REPOSITORY}/pulls/{pull}/reviews"),
            CannedResponse {
                status: 401,
                headers: vec![],
                body: serde_json::json!({"message": "Bad credentials"}),
            },
        )
        .unwrap();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(4));
    assert_eq!(project.github.reviews(REPOSITORY, pull).unwrap().len(), 1);

    // Next round between sweeps (+6m, no sweep, no notice): prior row stayed
    // intact, so retry writes directly with ZERO GET /pulls/{pull}/reviews.
    let reqs_before = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(6));
    let retry_reqs = &project.github.requests().unwrap()[reqs_before..];
    assert_eq!(
        retry_reqs
            .iter()
            .filter(|r| r.method == "GET"
                && r.path == format!("/repos/{REPOSITORY}/pulls/{pull}/reviews"))
            .count(),
        0,
        "known-refused 401 must keep prior row and retry without reading reviews: {retry_reqs:?}"
    );
    assert_eq!(
        retry_reqs
            .iter()
            .filter(|r| r.method == "POST"
                && r.path == format!("/repos/{REPOSITORY}/pulls/{pull}/reviews"))
            .count(),
        1,
        "retry after known-refused 401 must POST revised review directly: {retry_reqs:?}"
    );
    assert_eq!(project.github.reviews(REPOSITORY, pull).unwrap().len(), 2);
}
