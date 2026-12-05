//! `project/instrukt/spec/feature/work/approvals`: approvals
//! attributed to their observed source and bound to the evidence approved;
//! intent checked by its first other recipient.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use crate::fixtures::work as support;
use support::{Project, redact};

// spec: project/instrukt/spec/feature/work/approvals UC-AP3
#[test]
fn an_earlier_approval_carries_to_the_revised_outcome_only_under_a_current_review() {
    let project = Project::new();
    project.create(
        "nested-lists",
        "feature",
        "Keep the depth of nested lists when parsing Markdown.",
    );
    reviewed_prd(&project, "Lists keep their depth through parse and render.");
    // Stamp #5: the developer's approval of that outcome.
    project.ok([
        "stamp",
        "nested-lists",
        "--prd-approved",
        "--by",
        "human",
        "--session",
        "thread-host:thread-7",
    ]);
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd",
        "Lists keep their depth, and numbering restarts per level.",
    ]);

    let unreviewed = project
        .todo([
            "stamp",
            "nested-lists",
            "--prd-approved",
            "--carry-from",
            "5",
        ])
        .failure();
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd-review-findings",
        "No findings on the revision.",
    ]);
    project.ok([
        "stamp",
        "nested-lists",
        "--verdict",
        "approve",
        "--phase",
        "prd_review",
    ]);
    let carried = project.ok([
        "stamp",
        "nested-lists",
        "--prd-approved",
        "--carry-from",
        "5",
    ]);
    let shown = project.ok(["show", "nested-lists"]);

    insta::assert_snapshot!(
        "carried",
        redact(&format!(
            "{}---\n{carried}---\n{shown}",
            String::from_utf8_lossy(&unreviewed.get_output().stderr)
        ))
    );
}

// spec: project/instrukt/spec/feature/work/approvals UC-AP3
#[test]
fn a_review_whose_findings_changed_since_no_longer_supports_a_carry() {
    let project = Project::new();
    project.create(
        "nested-lists",
        "feature",
        "Keep the depth of nested lists when parsing Markdown.",
    );
    reviewed_prd(&project, "Lists keep their depth through parse and render.");
    // Stamp #5: the developer's approval of that outcome.
    project.ok([
        "stamp",
        "nested-lists",
        "--prd-approved",
        "--by",
        "human",
        "--session",
        "thread-host:thread-7",
    ]);
    // The outcome is revised and approved on review; then the review's
    // findings change, so that approval no longer stands.
    reviewed_prd(
        &project,
        "Lists keep their depth, and numbering restarts per level.",
    );
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd-review-findings",
        "Numbering must restart only for ordered lists.",
    ]);
    let before = project.ok(["show", "nested-lists"]);

    let refused = project
        .todo([
            "stamp",
            "nested-lists",
            "--prd-approved",
            "--carry-from",
            "5",
        ])
        .failure();

    assert_eq!(
        project.ok(["show", "nested-lists"]),
        before,
        "nothing was carried"
    );
    insta::assert_snapshot!(
        "carry-under-a-stale-review",
        redact(&String::from_utf8_lossy(&refused.get_output().stderr))
    );
}

/// Writes the prd version `text` of `nested-lists` and records its
/// independent review's approval.
fn reviewed_prd(project: &Project, text: &str) {
    project.ok(["artifacts", "write", "nested-lists", "prd", text]);
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd-review-findings",
        "No findings.",
    ]);
    project.ok([
        "stamp",
        "nested-lists",
        "--verdict",
        "approve",
        "--phase",
        "prd_review",
    ]);
}

// spec: project/instrukt/spec/feature/work/approvals UC-AP1
#[test]
fn an_approval_names_its_source_and_stays_bound_to_the_approved_evidence() {
    use crate::fixtures::flavor::{REPOSITORY as FLAVOR_REPO, Tracked};
    use instrukt_core::state_db::rusqlite::Connection;

    // 1. Local human approval attributes its observed session and stays bound to the approved evidence.
    let project = Project::new();
    project.create(
        "nested-lists",
        "feature",
        "Keep the depth of nested lists when parsing Markdown.",
    );
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd",
        "Lists keep their depth through parse and render.",
    ]);
    // The required review is complete.
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd-review-findings",
        "No findings.",
    ]);
    project.ok([
        "stamp",
        "nested-lists",
        "--verdict",
        "approve",
        "--phase",
        "prd_review",
    ]);

    let approved = project.ok([
        "stamp",
        "nested-lists",
        "--prd-approved",
        "--by",
        "human",
        "--session",
        "thread-host:thread-7",
    ]);
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd",
        "Lists keep their depth, and numbering restarts per level.",
    ]);
    let shown = project.ok(["show", "nested-lists"]);
    insta::assert_snapshot!("approved", redact(&format!("{approved}---\n{shown}")));

    // 2. GitHub-mention owner approval via `--github-comment` attributes `Actor::GitHub`,
    // source comment key/URL, writers, and HTML-comment-stripped words with zero `approval_attention`
    // rows even after subsequent writes (F-2); `--by human` and `--carry-from` are refused during
    // active AND unobservable `selected`-waiting GitHub-mention turns — directly and from a child binding.
    let tracked = Tracked::new(true);
    tracked.todo([
        "create",
        "gh-ap1",
        "Approve via GitHub mention.",
        "--kind",
        "feature",
        "--approved",
    ]);
    tracked.todo([
        "artifacts",
        "write",
        "gh-ap1",
        "prd",
        "Initial PRD awaiting human approval.",
    ]);
    tracked.todo([
        "artifacts",
        "write",
        "gh-ap1",
        "prd-review-findings",
        "PRD review passed.",
    ]);
    tracked.todo([
        "stamp",
        "gh-ap1",
        "--verdict",
        "approve",
        "--phase",
        "prd_review",
    ]);
    // Reflect the issue (todo is waiting_for_human_approval, so it stays undispatched until mentioned).
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);

    let issue_num = tracked.github.issues(FLAVOR_REPO)[0]["number"]
        .as_u64()
        .unwrap();
    tracked
        .github
        .set_collaborator_permission(FLAVOR_REPO, "alice", "admin");
    let comment_id = tracked.github.seed_comment(
        FLAVOR_REPO,
        issue_num,
        "alice",
        "OWNER",
        "@instruktai-author Looks good! <!-- secret-html-note --> Please approve the PRD.",
    );
    let comment_key = format!("issue-comment:{comment_id}");

    // Tick wakes orchestrator `s1` and hands over the mention into `runtime_inputs`.
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 1);
    let native_s1 = tracked.rt.native_id("s1");
    tracked.rt.consume("s1");

    // Bind a child worker (`planner/1`) onto `gh-ap1` while `s1` is executing the mention turn.
    let child_id = "child-planner-1";
    let child_session = format!("t3:{child_id}");
    let s1_wt = tracked.rt.worktree("s1").unwrap();
    tracked.rt.open_session_in(child_id, &s1_wt);
    let reserve_out = tracked
        .env
        .instrukt(&s1_wt)
        .env("T3CODE_THREAD_ID", &native_s1)
        .args([
            "todo", "attempt", "gh-ap1", "--role", "planner", "--brief", "-",
        ])
        .write_stdin("Plan brief.")
        .assert()
        .success();
    let reserved: serde_json::Value =
        serde_json::from_slice(&reserve_out.get_output().stdout).unwrap();
    let attempt_num = reserved["attempt"].as_u64().unwrap().to_string();
    let mut bind_args = vec![
        "todo".to_owned(),
        "bind".to_owned(),
        "gh-ap1".to_owned(),
        "--role".to_owned(),
        "planner".to_owned(),
        "--attempt".to_owned(),
        attempt_num,
        "--session".to_owned(),
        child_session,
    ];
    if let Some(wt) = reserved["worktree"].as_str() {
        bind_args.push("--worktree".to_owned());
        bind_args.push(wt.to_owned());
    }
    if let Some(branch) = reserved["branch"].as_str() {
        bind_args.push("--branch".to_owned());
        bind_args.push(branch.to_owned());
    }
    if let Some(base) = reserved["base"].as_str() {
        bind_args.push("--base".to_owned());
        bind_args.push(base.to_owned());
    }
    tracked
        .env
        .instrukt(&s1_wt)
        .env("T3CODE_THREAD_ID", &native_s1)
        .args(&bind_args)
        .assert()
        .success();

    // Direct `--by human` during active GitHub-mention turn is REFUSED.
    let err_direct = tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", &native_s1)
        .args(["todo", "stamp", "gh-ap1", "--prd-approved", "--by", "human"])
        .assert()
        .failure();
    let stderr_direct = String::from_utf8_lossy(&err_direct.get_output().stderr);
    assert!(
        stderr_direct.contains("--github-comment"),
        "expected refusal directing to --github-comment, got: {stderr_direct}"
    );

    // Child binding `--by human` while parent orchestrator is in a GitHub-mention turn is REFUSED.
    let err_child = tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", "child-planner-1")
        .args(["todo", "stamp", "gh-ap1", "--prd-approved", "--by", "human"])
        .assert()
        .failure();
    let stderr_child = String::from_utf8_lossy(&err_child.get_output().stderr);
    assert!(
        stderr_child.contains("--github-comment"),
        "expected child-binding refusal directing to --github-comment, got: {stderr_child}"
    );

    // Focused worker (`planner/1`) calling `todo reply` is REFUSED by capability authorization.
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", "child-planner-1")
        .args([
            "todo",
            "reply",
            "gh-ap1",
            "--comment",
            &comment_key,
            "--body",
            "Worker should not reply.",
        ])
        .assert()
        .failure();

    // Orchestrator records GitHub owner approval via `--github-comment`.
    let stamped_out = tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", &native_s1)
        .args([
            "todo",
            "stamp",
            "gh-ap1",
            "--prd-approved",
            "--github-comment",
            &comment_key,
        ])
        .assert()
        .success();
    let stamped_stdout = String::from_utf8_lossy(&stamped_out.get_output().stdout);
    assert!(stamped_stdout.contains("prd approved by a human"));

    let gh_show = tracked.todo(["show", "gh-ap1"]);
    assert!(gh_show.contains("by @alice"));
    assert!(gh_show.contains(&format!("({comment_key})")));
    assert!(gh_show.contains("writers alice"));
    assert!(gh_show.contains("Please approve the PRD."));
    assert!(!gh_show.contains("secret-html-note"));

    // Verify ZERO `approval_attention` rows were inserted — even after a subsequent write (`F-2`)!
    let db = Connection::open(tracked.env.instrukt_home().join("state/instrukt.db")).unwrap();
    let attention_count = || -> i64 {
        db.query_row("SELECT count(*) FROM approval_attention", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(attention_count(), 0);
    // Subsequent write must NOT backfill any `approval_attention` row from `save_in`.
    tracked.todo([
        "artifacts",
        "write",
        "gh-ap1",
        "prd",
        "Revised PRD after GitHub approval.",
    ]);
    tracked.todo([
        "artifacts",
        "write",
        "gh-ap1",
        "prd-review-findings",
        "Revised PRD review passed.",
    ]);
    tracked.todo([
        "stamp",
        "gh-ap1",
        "--verdict",
        "approve",
        "--phase",
        "prd_review",
    ]);
    assert_eq!(
        attention_count(),
        0,
        "save_in must never insert approval_attention rows for GitHub-attributed stamps"
    );

    // Find the GitHub approval stamp sequence number to verify `--carry-from` is also refused
    // during an active GitHub-mention turn (directly and from child binding).
    let gh_stamp_seq: u64 = db
        .query_row(
            "SELECT sequence FROM stamps WHERE source_comment_key = ?1",
            [&comment_key],
            |r| r.get(0),
        )
        .unwrap();
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", &native_s1)
        .args([
            "todo",
            "stamp",
            "gh-ap1",
            "--prd-approved",
            "--carry-from",
            &gh_stamp_seq.to_string(),
        ])
        .assert()
        .failure();
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", "child-planner-1")
        .args([
            "todo",
            "stamp",
            "gh-ap1",
            "--prd-approved",
            "--carry-from",
            &gh_stamp_seq.to_string(),
        ])
        .assert()
        .failure();

    // Unobservable `selected`-waiting GitHub-mention turn (`L-ARCH-1`) must also fail closed!
    tracked.tick(); // observe mention 1 entered
    tracked.github.seed_comment(
        FLAVOR_REPO,
        issue_num,
        "alice",
        "OWNER",
        "@instruktai-author follow-up mention for fail-closed test",
    );
    tracked
        .rt
        .fake()
        .flag(&format!("{native_s1}.lose-next-send"), true);
    tracked.tick(); // mention 2 stays `state='selected', waiting=1`
    let selected_waiting: i64 = db
        .query_row(
            "SELECT count(*) FROM runtime_inputs WHERE session=?1 AND kind='github_mention' AND state='selected' AND waiting=1",
            [&native_s1],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(selected_waiting, 1);

    // Make runtime state unobservable (`show-failure`) and verify BOTH direct and child `--by human` fail closed!
    tracked.rt.fake().flag("show-failure", true);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", &native_s1)
        .args(["todo", "stamp", "gh-ap1", "--prd-approved", "--by", "human"])
        .assert()
        .failure();
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", "child-planner-1")
        .args(["todo", "stamp", "gh-ap1", "--prd-approved", "--by", "human"])
        .assert()
        .failure();
    tracked.rt.fake().flag("show-failure", false);
}

// spec: project/instrukt/spec/feature/work/approvals UC-AP2
#[test]
fn the_first_other_recipient_checks_the_recorded_intent_against_its_conversation() {
    let mut project = Project::with_runtime(Some("T3CODE_THREAD_ID"));
    project.env.set_env("T3CODE_THREAD_ID", "author-1");
    project.create(
        "nested-lists",
        "feature",
        "Keep the depth of nested lists when parsing Markdown.",
    );

    project.env.set_env("T3CODE_THREAD_ID", "checker-2");
    let checked = project.ok([
        "stamp",
        "nested-lists",
        "--intent-checked",
        "--conversation",
        "t3:author-1",
    ]);
    project.env.set_env("T3CODE_THREAD_ID", "builder-3");
    let received = project.ok(["show", "nested-lists"]);

    insta::assert_snapshot!(
        "intent-checked",
        redact(&format!("{checked}---\n{received}"))
    );
}
