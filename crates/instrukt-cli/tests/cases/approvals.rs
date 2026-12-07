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
    let stderr_direct = String::from_utf8_lossy(&err_direct.get_output().stderr)
        .replace(&native_s1, "<orch-session>");

    // Child binding `--by human` while parent orchestrator is in a GitHub-mention turn is REFUSED.
    let err_child = tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", "child-planner-1")
        .args(["todo", "stamp", "gh-ap1", "--prd-approved", "--by", "human"])
        .assert()
        .failure();
    let stderr_child = String::from_utf8_lossy(&err_child.get_output().stderr)
        .replace(&native_s1, "<orch-session>");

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
    let gh_show = tracked
        .todo(["show", "gh-ap1"])
        .replace(&native_s1, "<orch-session>")
        .replace(&tracked.github.url(), "http://github.test");
    insta::assert_snapshot!(
        "github-comment-approval-and-turn-guards",
        redact(&format!(
            "direct refusal:\n{stderr_direct}---\nchild refusal:\n{stderr_child}---\nstamp output:\n{stamped_stdout}---\n{gh_show}"
        ))
    );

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

// spec: project/instrukt/spec/feature/work/approvals UC-AP5
#[test]
fn owner_removing_needs_sign_off_records_sign_off_while_non_owner_is_ignored_and_restored() {
    use crate::fixtures::flavor::{REPOSITORY as FLAVOR_REPO, Tracked};
    use instrukt_core::state_db::rusqlite::Connection;

    let tracked = Tracked::without_nats(true);
    let cfg = tracked.repo.read("instrukt.yaml");
    tracked.repo.write(
        "instrukt.yaml",
        &cfg.replace(
            "workflow: {domain: acme}",
            "workflow: {domain: acme, irreversible_sign_off: true}",
        ),
    );
    tracked.todo([
        "create",
        "gh-ap5",
        "Drop legacy audit table.",
        "--kind",
        "change",
        "--approved",
    ]);
    tracked.todo([
        "artifacts",
        "write",
        "gh-ap5",
        "implementation-plan",
        "Drop the legacy audit table after archiving.",
    ]);
    tracked.todo([
        "artifacts",
        "write",
        "gh-ap5",
        "plan-review-findings",
        "Plan approved.",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", "plan-reviewer")
        .args([
            "todo",
            "stamp",
            "gh-ap5",
            "--verdict",
            "approve",
            "--phase",
            "plan_review",
        ])
        .assert()
        .success();
    tracked.todo([
        "stamp",
        "gh-ap5",
        "--irreversible",
        "true",
        "--reason",
        "permanently drops audit table",
    ]);

    // First tick reflects issue, uploads preparation artifacts, applies needs-sign-off, does not dispatch.
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);
    let issue_num = tracked.github.issues(FLAVOR_REPO)[0]["number"]
        .as_u64()
        .unwrap();
    let sorted_labels = || -> String {
        let mut names: Vec<String> =
            tracked.github.issue(FLAVOR_REPO, issue_num).unwrap()["labels"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|l| l["name"].as_str().map(str::to_owned))
                .collect();
        names.sort();
        names.join(", ")
    };
    insta::assert_snapshot!(
        sorted_labels(),
        @"instrukt, kind:change, needs-sign-off, status:active"
    );

    // Non-owner write collaborator removes needs-sign-off: ignored, no stamp, label restored on same tick.
    tracked
        .github
        .set_collaborator_permission(FLAVOR_REPO, "bob", "write");
    tracked.github.edit_issue(FLAVOR_REPO, issue_num, |issue| {
        issue.labels.retain(|l| l != "needs-sign-off");
    });
    let bob_event_id = tracked.github.seed_event(
        FLAVOR_REPO,
        issue_num,
        serde_json::json!({
            "event": "unlabeled",
            "label": {"name": "needs-sign-off"},
            "actor": {"login": "bob", "id": 201, "node_id": "U_201", "type": "User"},
            "created_at": "2026-11-06T11:00:00Z"
        }),
    );

    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);
    insta::assert_snapshot!(
        sorted_labels(),
        @"instrukt, kind:change, needs-sign-off, status:active"
    );

    let db = Connection::open(tracked.env.instrukt_home().join("state/instrukt.db")).unwrap();
    let action_recorded = |action_id: u64| -> i64 {
        db.query_row(
            "SELECT count(*) FROM github_label_actions WHERE issue_number = ?1 AND action_id = ?2",
            [issue_num, action_id],
            |r| r.get(0),
        )
        .unwrap()
    };
    let approval_count = || -> i64 {
        db.query_row(
            "SELECT count(*) FROM stamps WHERE fact = 'approval'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(action_recorded(bob_event_id), 1);
    assert_eq!(approval_count(), 0);

    // Project owner removes needs-sign-off: accepted, records GitHub-attributed irreversibility
    // sign-off with source_action, NULL source_comment_key, zero approval_attention rows, and dispatches!
    tracked
        .github
        .set_collaborator_permission(FLAVOR_REPO, "alice", "admin");
    tracked.github.edit_issue(FLAVOR_REPO, issue_num, |issue| {
        issue.labels.retain(|l| l != "needs-sign-off");
    });
    let alice_event_id = tracked.github.seed_event(
        FLAVOR_REPO,
        issue_num,
        serde_json::json!({
            "event": "unlabeled",
            "label": {"name": "needs-sign-off"},
            "actor": {"login": "alice", "id": 202, "node_id": "U_202", "type": "User"},
            "created_at": "2026-11-06T11:05:00Z"
        }),
    );

    tracked.tick();
    assert_eq!(
        tracked.rt.started_count(),
        1,
        "owner sign-off must release the wait and allow pickup on the same tick"
    );
    insta::assert_snapshot!(sorted_labels(), @"instrukt, kind:change, status:active");

    assert_eq!(action_recorded(alice_event_id), 1);
    assert_eq!(approval_count(), 1);

    let (evidence_json, comment_key): (String, Option<String>) = db
        .query_row(
            "SELECT evidence, source_comment_key FROM stamps WHERE fact = 'approval' ORDER BY sequence DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let payload: serde_json::Value = serde_json::from_str(&evidence_json).unwrap();
    assert_eq!(payload["source_action"]["issue"], issue_num);
    assert_eq!(payload["source_action"]["action_id"], alice_event_id);
    assert!(comment_key.is_none());

    let attention_count: i64 = db
        .query_row("SELECT count(*) FROM approval_attention", [], |r| r.get(0))
        .unwrap();
    assert_eq!(attention_count, 0);

    let shown = tracked
        .todo(["show", "gh-ap5"])
        .replace(&tracked.rt.native_id("s1"), "<orch-session>");
    insta::assert_snapshot!(redact(&shown), @"
    gh-ap5 · change · active
    identity: <id 1>
    record status: active
    created: <time> by Test Developer
    revision: 9
    intent:
      Drop legacy audit table.
    reflection: reflected to GitHub
    issue: #1
    claim: held since <time> by session t3:<orch-session>
    hold: none
    sessions:
      todo-orchestrator/1: t3:<orch-session>
        key: instrukt:todo:demo/<id 1>:todo-orchestrator:1
        branch: gh-ap5/work; base: <commit 1>
        worktree: [TMP]/t3-state/worktrees/<orch-session>
    artifacts:
      input (1 version)
        <digest 1> by Test Developer at <time>
      implementation-plan (1 version)
        <digest 2> by Test Developer at <time>
      plan-review-findings (1 version)
        <digest 3> by Test Developer at <time>
    stamps:
      #4 <time> plan_review verdict approve — target <digest 2>, report <digest 3> — by session t3:plan-reviewer, model unknown, eval <digest 4>
      #5 <time> irreversible: true — permanently drops audit table — by Test Developer, eval <digest 4>
      #6 <time> irreversibility approved by a human — <digest 5>, action #1#1018 (needs-sign-off unlabeled) — by @alice, eval <digest 4>
    workspace:
      branch: gh-ap5/work
      worktree: [TMP]/t3-state/worktrees/<orch-session> (clean)
      head: <commit 1>
    irreversible: true (permanently drops audit table; by Test Developer #5)
    irreversibility sign-off: approved by human (<digest 5>)
    ");
}

#[test]
fn github_mention_irreversibility_sign_off_request_changes_and_turn_guard() {
    use crate::fixtures::flavor::{REPOSITORY as FLAVOR_REPO, Tracked};
    use instrukt_core::state_db::rusqlite::Connection;

    let tracked = Tracked::without_nats(true);
    let cfg = tracked.repo.read("instrukt.yaml");
    tracked.repo.write(
        "instrukt.yaml",
        &cfg.replace(
            "workflow: {domain: acme}",
            "workflow: {domain: acme, irreversible_sign_off: true}",
        ),
    );
    tracked.todo([
        "create",
        "gh-irr-mention",
        "Migrate payment tokens.",
        "--kind",
        "change",
        "--approved",
    ]);
    tracked.todo([
        "artifacts",
        "write",
        "gh-irr-mention",
        "implementation-plan",
        "Re-key payment tokens in place.",
    ]);
    tracked.todo([
        "artifacts",
        "write",
        "gh-irr-mention",
        "plan-review-findings",
        "Plan approved.",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", "plan-reviewer")
        .args([
            "todo",
            "stamp",
            "gh-irr-mention",
            "--verdict",
            "approve",
            "--phase",
            "plan_review",
        ])
        .assert()
        .success();
    tracked.todo([
        "stamp",
        "gh-irr-mention",
        "--irreversible",
        "true",
        "--reason",
        "in-place token re-keying cannot be reverted",
    ]);

    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);
    let issue_num = tracked.github.issues(FLAVOR_REPO)[0]["number"]
        .as_u64()
        .unwrap();
    tracked
        .github
        .set_collaborator_permission(FLAVOR_REPO, "alice", "admin");
    let changes_comment_id = tracked.github.seed_comment(
        FLAVOR_REPO,
        issue_num,
        "alice",
        "OWNER",
        "@instruktai-author Please add a backup export step before re-keying.",
    );
    let changes_key = format!("issue-comment:{changes_comment_id}");

    // Mention wakes orchestrator s1.
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 1);
    let native_s1 = tracked.rt.native_id("s1");
    tracked.rt.consume("s1");

    // Direct `--irreversible-sign-off --by human` is REFUSED during active GitHub-mention turn.
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", &native_s1)
        .args([
            "todo",
            "stamp",
            "gh-irr-mention",
            "--irreversible-sign-off",
            "--by",
            "human",
        ])
        .assert()
        .failure();

    // Orchestrator records `--request-changes irreversibility --github-comment`.
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", &native_s1)
        .args([
            "todo",
            "stamp",
            "gh-irr-mention",
            "--request-changes",
            "irreversibility",
            "--github-comment",
            &changes_key,
        ])
        .assert()
        .success();

    // Owner follows up with approval mention; orchestrator stamps `--irreversible-sign-off --github-comment`.
    let approve_comment_id = tracked.github.seed_comment(
        FLAVOR_REPO,
        issue_num,
        "alice",
        "OWNER",
        "@instruktai-author Backup export verified externally — signed off to proceed.",
    );
    let approve_key = format!("issue-comment:{approve_comment_id}");
    tracked.tick();
    tracked.rt.consume("s1");

    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", &native_s1)
        .args([
            "todo",
            "stamp",
            "gh-irr-mention",
            "--irreversible-sign-off",
            "--github-comment",
            &approve_key,
        ])
        .assert()
        .success();

    let db = Connection::open(tracked.env.instrukt_home().join("state/instrukt.db")).unwrap();
    let attention_count: i64 = db
        .query_row("SELECT count(*) FROM approval_attention", [], |r| r.get(0))
        .unwrap();
    assert_eq!(attention_count, 0);

    let shown = tracked
        .todo(["show", "gh-irr-mention"])
        .replace(&native_s1, "<orch-session>")
        .replace(&tracked.github.url(), "http://github.test");
    insta::assert_snapshot!(redact(&shown), @"
    gh-irr-mention · change · active
    identity: <id 1>
    record status: active
    created: <time> by Test Developer
    revision: 10
    intent:
      Migrate payment tokens.
    reflection: pending: not yet reflected
    issue: #1
    claim: held since <time> by session t3:<orch-session>
    hold: none
    sessions:
      todo-orchestrator/1: t3:<orch-session>
        key: instrukt:todo:demo/<id 1>:todo-orchestrator:1
        branch: gh-irr-mention/work; base: <commit 1>
        worktree: [TMP]/t3-state/worktrees/<orch-session>
    artifacts:
      input (1 version)
        <digest 1> by Test Developer at <time>
      implementation-plan (1 version)
        <digest 2> by Test Developer at <time>
      plan-review-findings (1 version)
        <digest 3> by Test Developer at <time>
    stamps:
      #4 <time> plan_review verdict approve — target <digest 2>, report <digest 3> — by session t3:plan-reviewer, model unknown, eval <digest 4>
      #5 <time> irreversible: true — in-place token re-keying cannot be reverted — by Test Developer, eval <digest 4>
      #6 <time> changes requested on irreversibility: @instruktai-author Please add a backup export step before re-keying. — <digest 5>, source https://github.test/acme/demo/issues/1#issuecomment-1016, writers alice — by @alice (issue-comment:1016), eval <digest 4>
      #7 <time> irreversibility approved by a human — <digest 5>, source https://github.test/acme/demo/issues/1#issuecomment-1018, writers alice — words: @instruktai-author Backup export verified externally — signed off to proceed. — by @alice (issue-comment:1018), eval <digest 4>
    workspace:
      branch: gh-irr-mention/work
      worktree: [TMP]/t3-state/worktrees/<orch-session> (clean)
      head: <commit 1>
    irreversible: true (in-place token re-keying cannot be reverted; by Test Developer #5)
    irreversibility sign-off: approved by human (<digest 5>)
    ");
}
