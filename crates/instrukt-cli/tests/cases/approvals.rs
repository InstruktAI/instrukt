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
    project.ok_as(
        "thread-7",
        ["stamp", "nested-lists", "--prd-approved", "--by", "human"],
    );
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd",
        "Lists keep their depth, and numbering restarts per level.",
    ]);

    let before = project.ok(["show", "nested-lists"]);
    let unreviewed = project
        .todo([
            "stamp",
            "nested-lists",
            "--prd-approved",
            "--carry-from",
            "5",
        ])
        .failure();
    assert_eq!(project.ok(["show", "nested-lists"]), before);
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd-review-findings",
        "No findings on the revision.",
    ]);
    project.ok_as(
        "prd-reviewer-1",
        [
            "stamp",
            "nested-lists",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );
    let carried = project.ok_as(
        "thread-9",
        [
            "stamp",
            "nested-lists",
            "--prd-approved",
            "--carry-from",
            "5",
        ],
    );
    let shown = project.ok(["show", "nested-lists"]);

    insta::assert_snapshot!(
        "carried",
        redact(&format!(
            "{}---\n{carried}---\n{shown}",
            String::from_utf8_lossy(&unreviewed.get_output().stderr)
        ))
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
    project.ok_as(
        "prd-reviewer-1",
        [
            "stamp",
            "nested-lists",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );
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
    // Premature human PRD approval before an independent prd_review verdict is refused without mutating the record.
    let before_premature = project.ok(["show", "nested-lists"]);
    project
        .todo(["stamp", "nested-lists", "--prd-approved", "--by", "human"])
        .failure();
    assert_eq!(project.ok(["show", "nested-lists"]), before_premature);

    // The required independent review is complete (a non-session person self-review is refused).
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd-review-findings",
        "No findings.",
    ]);
    project
        .todo([
            "stamp",
            "nested-lists",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ])
        .failure();
    project.ok_as(
        "prd-reviewer-1",
        [
            "stamp",
            "nested-lists",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );

    // An approval is recorded only under the session that records it.
    let before_foreign = project.ok(["show", "nested-lists"]);
    project
        .env
        .instrukt(project.repo.path())
        .env("T3CODE_THREAD_ID", "thread-7")
        .args(["todo", "stamp", "nested-lists", "--prd-approved"])
        .args(["--by", "human", "--session", "t3:thread-8"])
        .assert()
        .failure();
    assert_eq!(project.ok(["show", "nested-lists"]), before_foreign);

    let approved = project.ok_as(
        "thread-7",
        [
            "stamp",
            "nested-lists",
            "--prd-approved",
            "--by",
            "human",
            "--reason",
            "\"Yes, build it.\" (2026-07-14 09:12)",
        ],
    );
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
    tracked.todo_as(
        "prd-reviewer-1",
        [
            "stamp",
            "gh-ap1",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );
    // Reflect the issue (todo is waiting_for_human_approval, so it stays undispatched until mentioned).
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);

    let issue_num = tracked.github.issues(FLAVOR_REPO).unwrap()[0]["number"]
        .as_u64()
        .unwrap();
    tracked
        .github
        .set_collaborator_permission(FLAVOR_REPO, "alice", "admin")
        .unwrap();
    let comment_id = tracked
        .github
        .seed_comment(
            FLAVOR_REPO,
            issue_num,
            "alice",
            "OWNER",
            "@instruktai-author Looks good! <!-- secret-html-note --> Please approve the PRD.",
        )
        .unwrap();
    let comment_key = format!("issue-comment:{comment_id}");

    // Sweep wakes orchestrator `s1` and hands over the mention into `runtime_inputs`.
    tracked.tick_sweep();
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
    tracked.todo_as(
        "prd-reviewer-1",
        [
            "stamp",
            "gh-ap1",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );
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
    tracked
        .github
        .seed_comment(
            FLAVOR_REPO,
            issue_num,
            "alice",
            "OWNER",
            "@instruktai-author follow-up mention for fail-closed test",
        )
        .unwrap();
    tracked
        .rt
        .fake()
        .flag(&format!("{native_s1}.lose-next-send"), true);
    tracked.tick_sweep(); // mention 2 stays `state='selected', waiting=1`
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
    tracked.repo.commit("config: enable irreversible sign-off");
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
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "gh-ap5", "--build-started"])
        .assert()
        .failure();

    // First tick reflects issue, uploads preparation artifacts, applies needs-sign-off, does not dispatch.
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);
    let issue_num = tracked.github.issues(FLAVOR_REPO).unwrap()[0]["number"]
        .as_u64()
        .unwrap();
    let sorted_labels = || -> String {
        let mut names: Vec<String> = tracked
            .github
            .issue(FLAVOR_REPO, issue_num)
            .unwrap()
            .unwrap()["labels"]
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
        .set_collaborator_permission(FLAVOR_REPO, "bob", "write")
        .unwrap();
    tracked
        .github
        .edit_issue(FLAVOR_REPO, issue_num, |issue| {
            issue.labels.retain(|l| l != "needs-sign-off");
        })
        .unwrap();
    let bob_event_id = tracked
        .github
        .seed_event(
            FLAVOR_REPO,
            issue_num,
            serde_json::json!({
                "event": "unlabeled",
                "label": {"name": "needs-sign-off"},
                "actor": {"login": "bob", "id": 201, "node_id": "U_201", "type": "User"},
                "created_at": "2026-11-06T11:00:00Z"
            }),
        )
        .unwrap();

    tracked.tick_sweep();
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
        .set_collaborator_permission(FLAVOR_REPO, "alice", "admin")
        .unwrap();
    tracked
        .github
        .edit_issue(FLAVOR_REPO, issue_num, |issue| {
            issue.labels.retain(|l| l != "needs-sign-off");
        })
        .unwrap();
    let alice_event_id = tracked
        .github
        .seed_event(
            FLAVOR_REPO,
            issue_num,
            serde_json::json!({
                "event": "unlabeled",
                "label": {"name": "needs-sign-off"},
                "actor": {"login": "alice", "id": 202, "node_id": "U_202", "type": "User"},
                "created_at": "2026-11-06T11:05:00Z"
            }),
        )
        .unwrap();

    tracked.tick_sweep();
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
    revision: 10
    intent:
      Drop legacy audit table.
    reflection: reflected to GitHub
    issue: #1
    claim: held since <time> by session t3:<orch-session>
    hold: none
    sessions:
      todo-owner/1: t3:<orch-session>
        key: instrukt:todo:demo/<id 1>:todo-owner:1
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
      #6 <time> irreversibility wait — preparation <digest 5> — by Test Developer, eval <digest 4>
      #7 <time> irreversibility approved by a human — <digest 5>, action #1#1018 (needs-sign-off unlabeled) — by @alice, eval <digest 4>
    workspace:
      branch: gh-ap5/work
      worktree: [TMP]/t3-state/worktrees/<orch-session> (clean)
      head: <commit 1>
    irreversible: true (permanently drops audit table; by Test Developer #5)
    irreversibility sign-off: approved by human (<digest 5>)
    ");
}

/// The orchestrator of `gh-irr-mention`, woken at the todo's sign-off gate by
/// an owner's comment that asks for a change; returns that comment's key and
/// the session, whose turn runs.
fn mentioned_at_a_sign_off(
    tracked: crate::fixtures::flavor::Tracked,
) -> (crate::fixtures::flavor::Tracked, String, String) {
    use crate::fixtures::flavor::REPOSITORY as FLAVOR_REPO;

    let cfg = tracked.repo.read("instrukt.yaml");
    tracked.repo.write(
        "instrukt.yaml",
        &cfg.replace(
            "workflow: {domain: acme}",
            "workflow: {domain: acme, irreversible_sign_off: true}",
        ),
    );
    tracked.repo.commit("config: enable irreversible sign-off");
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
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "gh-irr-mention", "--build-started"])
        .assert()
        .failure();

    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);
    let issue_num = tracked.github.issues(FLAVOR_REPO).unwrap()[0]["number"]
        .as_u64()
        .unwrap();
    tracked
        .github
        .set_collaborator_permission(FLAVOR_REPO, "alice", "admin")
        .unwrap();
    let changes_comment_id = tracked
        .github
        .seed_comment(
            FLAVOR_REPO,
            issue_num,
            "alice",
            "OWNER",
            "@instruktai-author Please add a backup export step before re-keying.",
        )
        .unwrap();
    let changes_key = format!("issue-comment:{changes_comment_id}");

    // Mention wakes orchestrator s1 on due sweep.
    tracked.tick_sweep();
    assert_eq!(tracked.rt.started_count(), 1);
    let native_s1 = tracked.rt.native_id("s1");
    tracked.rt.consume("s1");
    (tracked, changes_key, native_s1)
}

#[test]
fn github_mention_irreversibility_sign_off_request_changes_and_turn_guard() {
    use crate::fixtures::flavor::REPOSITORY as FLAVOR_REPO;
    use instrukt_core::state_db::rusqlite::Connection;

    let (tracked, changes_key, native_s1) =
        mentioned_at_a_sign_off(crate::fixtures::flavor::Tracked::without_nats(true));
    let issue_num = tracked.github.issues(FLAVOR_REPO).unwrap()[0]["number"]
        .as_u64()
        .unwrap();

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
    let approve_comment_id = tracked
        .github
        .seed_comment(
            FLAVOR_REPO,
            issue_num,
            "alice",
            "OWNER",
            "@instruktai-author Backup export verified externally — signed off to proceed.",
        )
        .unwrap();
    let approve_key = format!("issue-comment:{approve_comment_id}");
    tracked.tick_sweep();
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
    revision: 11
    intent:
      Migrate payment tokens.
    reflection: pending: not yet reflected
    issue: #1
    claim: held since <time> by session t3:<orch-session>
    hold: none
    sessions:
      todo-owner/1: t3:<orch-session>
        key: instrukt:todo:demo/<id 1>:todo-owner:1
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
      #6 <time> irreversibility wait — preparation <digest 5> — by Test Developer, eval <digest 4>
      #7 <time> changes requested on irreversibility: @instruktai-author Please add a backup export step before re-keying. — <digest 5>, source https://github.test/acme/demo/issues/1#issuecomment-1016, writers alice — by @alice (issue-comment:1016), eval <digest 4>
      #8 <time> irreversibility approved by a human — <digest 5>, source https://github.test/acme/demo/issues/1#issuecomment-1018, writers alice — words: @instruktai-author Backup export verified externally — signed off to proceed. — by @alice (issue-comment:1018), eval <digest 4>
    workspace:
      branch: gh-irr-mention/work
      worktree: [TMP]/t3-state/worktrees/<orch-session> (clean)
      head: <commit 1>
    irreversible: true (in-place token re-keying cannot be reverted; by Test Developer #5)
    irreversibility sign-off: approved by human (<digest 5>)
    ");
}

#[test]
fn a_mention_turn_that_goes_on_after_its_quota_ran_out_twice_stays_a_mention_turn() {
    let (tracked, changes_key, session) =
        mentioned_at_a_sign_off(crate::fixtures::flavor::Tracked::new(true));
    crate::common::agent_profiles(
        &tracked.env,
        "roles: {todo-owner: {github_app: author, candidates: [{profile: codex, model: gpt-6.1-sol, effort: high}, {profile: claude, model: claude-opus-5-5, effort: high}, {profile: claude, model: claude-sonnet-5-6, effort: low}]}}",
    );
    for continued in 1..=2 {
        tracked
            .rt
            .fake()
            .run_out("s1", Some("2099-01-01T00:00:00Z"));
        tracked.tick();
        assert_eq!(tracked.rt.fake().continuations().len(), continued);
    }
    let stamp = |decision: &[&str]| {
        tracked
            .env
            .instrukt(tracked.repo.path())
            .env("T3CODE_THREAD_ID", &session)
            .args(["todo", "stamp", "gh-irr-mention"])
            .args(decision)
            .assert()
    };
    stamp(&["--irreversible-sign-off", "--by", "human"]).failure();
    stamp(&[
        "--request-changes",
        "irreversibility",
        "--github-comment",
        &changes_key,
    ])
    .success();
}

#[test]
fn prd_review_attempt_enforces_unchanged_head_and_non_stale_replay() {
    use crate::fixtures::workflow::Crew;
    use std::path::PathBuf;

    let crew = Crew::new();
    let slug = "prd-review-attempt";
    crew.project
        .create(slug, "feature", "Enforce PRD review attempt integrity.");
    crew.next("work", slug);
    crew.write(slug, "prd", "Initial PRD v1.");
    crew.write(slug, "prd-review-findings", "Independent findings v1.");

    // 1. A prd-reviewer attempt that moves the workspace head is refused.
    let mut_reviewer = crew.worker(slug, "prd-reviewer", None);
    let mut_id = mut_reviewer["session"].as_str().unwrap().to_owned();
    let wt = PathBuf::from(mut_reviewer["worktree"].as_str().unwrap());
    let base_head = crew.project.env.git(&wt, ["rev-parse", "HEAD"]);
    std::fs::write(wt.join("rogue.txt"), "should not commit\n").unwrap();
    crew.project.env.git(&wt, ["add", "rogue.txt"]);
    crew.project
        .env
        .git(&wt, ["commit", "--quiet", "-m", "chore: rogue"]);
    let moved_err = crew
        .project
        .env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", mut_id.strip_prefix("t3:").unwrap())
        .args([
            "todo",
            "stamp",
            slug,
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&moved_err.get_output().stderr)
            .contains("did not change the workspace head")
    );
    // Reset back to base_head so the clean reviewer attempt can complete and release atomically.
    crew.project
        .env
        .git(&wt, ["reset", "--hard", "--quiet", &base_head]);
    let first = crew
        .project
        .env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", mut_id.strip_prefix("t3:").unwrap())
        .args([
            "todo",
            "stamp",
            slug,
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ])
        .assert()
        .success();
    // Unchanged replay while still current returns the retained stamp.
    let replay = crew
        .project
        .env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", mut_id.strip_prefix("t3:").unwrap())
        .args([
            "todo",
            "stamp",
            slug,
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ])
        .assert()
        .success();
    assert_eq!(first.get_output().stdout, replay.get_output().stdout);

    // 2. Rewriting PRD and reverting back to v1 bytes invalidates the earlier review:
    // direct --prd-approved is refused, and calling prd_review again records a new
    // stamp instead of replaying the superseded one.
    crew.write(slug, "prd", "Revised PRD v2.");
    crew.write(slug, "prd", "Initial PRD v1.");
    crew.project
        .env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", "lead-1")
        .args(["todo", "stamp", slug, "--prd-approved", "--by", "human"])
        .assert()
        .failure();

    let fresh_stamp = crew
        .project
        .env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", mut_id.strip_prefix("t3:").unwrap())
        .args([
            "todo",
            "stamp",
            slug,
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ])
        .assert()
        .success();
    assert_eq!(fresh_stamp.get_output().stdout, first.get_output().stdout);
    // Because it recorded a fresh stamp (not a stale replay), human PRD approval now succeeds!
    crew.stamp(slug, &["--prd-approved", "--by", "human"]);
    let ledger: serde_json::Value =
        serde_json::from_str(&crew.todo(["show", slug, "--json"])).unwrap();
    assert_eq!(
        ledger["ledger"]["gates"]["prd_approval"]["status"],
        "approved"
    );
}
