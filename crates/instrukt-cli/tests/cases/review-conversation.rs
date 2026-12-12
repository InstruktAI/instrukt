//! `project/instrukt/spec/feature/work/review-conversation`:
//! Forge-backed PR co-review conversation without `@mention`, pre-merge verdict
//! revision and successor takeover, owner gate engagement and release, and
//! project-level `review.owner_approval: true`.

use crate::common::github::PullSeed;
use crate::fixtures::reviewed::{REPOSITORY, Reviewed};

fn revision(project: &Reviewed) -> String {
    let out = project
        .env
        .run(project.root(), ["config", "get", "--revision"])
        .success();
    String::from_utf8_lossy(&out.get_output().stdout)
        .trim()
        .to_owned()
}

fn patch_project(project: &Reviewed, yaml: &str) -> anyhow::Result<()> {
    project
        .env
        .instrukt(project.root())
        .args([
            "config",
            "patch",
            "--revision",
            &revision(project),
            "--yaml",
            yaml,
        ])
        .assert()
        .success();
    project.repo.commit("config: update project layer");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    project
        .github
        .set_branch(REPOSITORY, "main", &project.repo.head())?;
    Ok(())
}

fn newest_review_status(project: &Reviewed, sha: &str) -> anyhow::Result<Option<(String, String)>> {
    Ok(project
        .github
        .statuses(REPOSITORY, sha)?
        .into_iter()
        .find(|s| s["context"] == "instrukt/review")
        .map(|s| {
            (
                s["state"].as_str().unwrap_or_default().to_owned(),
                s["description"].as_str().unwrap_or_default().to_owned(),
            )
        }))
}

fn normalize_coreview(project: &Reviewed, text: &str) -> String {
    let scrubbed = text
        .replace(&project.root().to_string_lossy().into_owned(), "<repo>")
        .replace(
            &project.env.instrukt_home().to_string_lossy().into_owned(),
            "<home>",
        );
    crate::fixtures::work::redact(&scrubbed)
}

fn logged_events(project: &Reviewed, name: &str) -> Vec<serde_json::Value> {
    let db = project
        .env
        .instrukt_home()
        .join("state")
        .join("instrukt.db");
    let Ok(conn) = instrukt_core::state_db::rusqlite::Connection::open(db) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare("SELECT payload FROM events WHERE name = ?1 ORDER BY seq ASC")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([name], |row| row.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.filter_map(|raw| raw.ok().and_then(|s| serde_json::from_str(&s).ok()))
        .collect()
}

fn enable_fast_sweep(project: &Reviewed) {
    let global = project.env.instrukt_home().join("instrukt.yaml");
    let updated: Result<(), Box<dyn std::error::Error>> = (|| {
        let raw = std::fs::read(&global)?;
        let mut cfg: serde_yaml_ng::Value = serde_yaml_ng::from_slice(&raw)?;
        cfg["runner"]["sweep"] = serde_yaml_ng::Value::String("1m".into());
        std::fs::write(&global, serde_yaml_ng::to_string(&cfg)?)?;
        Ok(())
    })();
    assert!(updated.is_ok(), "update global runner.sweep: {updated:?}");
}

// spec: project/instrukt/spec/feature/work/review-conversation UC-CR1
#[test]
fn collaborator_coreview_wakes_live_reviewer_with_coordinates_only_and_replies_as_reviewer() {
    let mut project = Reviewed::opted_in();
    enable_fast_sweep(&project);
    project
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "write")
        .unwrap()
        .set_collaborator_permission(REPOSITORY, "stranger", "read")
        .unwrap()
        .set_account("ci-helper[bot]", "Bot")
        .unwrap();

    let head = project.push("feature", "one.txt");
    let pr = project.open("feature", false);

    project.tick();
    assert_eq!(project.rt.started_count(), 1);
    let rev = project.rt.native_id("s1");
    project.record(&rev, &head, "approve").success();
    project.rt.consume("s1");
    project.rt.set_status("s1", "ended ok");

    let t1 = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(2);
    project.tick_at(t1);
    assert_eq!(
        newest_review_status(&project, &head)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into())
    );
    let sent_before = project.rt.sent_count("s1");

    // Seed collaborator native review, inline diff comment, and PR conversation
    // comment — none mentioning the reviewer handle — plus a non-collaborator
    // comment and a bot comment.
    let review_id = project
        .github
        .seed_review(
            REPOSITORY,
            pr,
            "alice",
            "COMMENTED",
            "Please check the nil edge case in parser.",
        )
        .unwrap();
    let inline_id = project
        .github
        .seed_pull_comment(
            REPOSITORY,
            pr,
            "alice",
            "COLLABORATOR",
            "This line drops the trailing newline.",
            None,
        )
        .unwrap();
    project
        .github
        .seed_comment(
            REPOSITORY,
            pr,
            "stranger",
            "NONE",
            "@instruktai-reviewer please approve this from outside.",
        )
        .unwrap();
    project
        .github
        .seed_comment(
            REPOSITORY,
            pr,
            "ci-helper[bot]",
            "NONE",
            "Automated coverage report.",
        )
        .unwrap();

    let t2 = t1 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t2);

    // Live reviewer receives coordinates-only wake(s) without raw GitHub body text.
    assert!(
        project.rt.sent_count("s1") > sent_before,
        "collaborator co-review input must wake the live reviewer without @mention"
    );
    let input_log = project.rt.input_log("s1");
    insta::assert_snapshot!(
        "coreview-reviewer-input-log",
        normalize_coreview(&project, &input_log)
    );

    // Non-collaborator received one collaborators-only fixed reply from project App;
    // bot and non-collaborator emitted zero co-review wake events.
    let wakes = logged_events(&project, "runner.review_input_received");
    assert_eq!(
        wakes.len(),
        2,
        "only collaborator review + inline comment wake reviewer, not stranger or bot: {wakes:?}"
    );
    let pr_comments_after_t2 = project.github.comments(REPOSITORY, pr).unwrap();
    let refusal_replies: Vec<_> = pr_comments_after_t2
        .iter()
        .filter(|c| c["user"]["login"] == "instruktai[bot]")
        .collect();
    assert_eq!(
        refusal_replies.len(),
        1,
        "project App posts one collaborators-only reply for non-collaborator"
    );

    // Repeating tick produces no duplicate wakes and no duplicate refusal reply.
    project.tick_at(t2 + jiff::SignedDuration::from_secs(30));
    assert_eq!(
        logged_events(&project, "runner.review_input_received").len(),
        2
    );
    assert_eq!(
        project
            .github
            .comments(REPOSITORY, pr)
            .unwrap()
            .iter()
            .filter(|c| c["user"]["login"] == "instruktai[bot]")
            .count(),
        1
    );

    // Reviewer reads admitted input on demand via `instrukt review read`.
    let inline_key = format!("pr-review-comment:{inline_id}");
    let read_out = project
        .as_session(&rev)
        .args([
            "review",
            "read",
            "--pull",
            &pr.to_string(),
            "--comment",
            &inline_key,
        ])
        .assert()
        .success();
    let read_stdout = String::from_utf8_lossy(&read_out.get_output().stdout);
    insta::assert_snapshot!(
        "coreview-review-read-inline",
        normalize_coreview(&project, &read_stdout)
    );

    // Reviewer replies in-thread under the reviewer bot identity.
    project
        .as_session(&rev)
        .args([
            "review",
            "reply",
            "--pull",
            &pr.to_string(),
            "--comment",
            &inline_key,
            "--body",
            "Good catch, checking the trailing newline handling now.",
        ])
        .assert()
        .success();
    let inline_replies: Vec<_> = project
        .github
        .pull_comments(REPOSITORY, pr)
        .unwrap()
        .into_iter()
        .filter(|c| c["in_reply_to_id"] == inline_id)
        .collect();
    assert_eq!(inline_replies.len(), 1);
    assert_eq!(
        inline_replies[0]["user"]["login"],
        "instruktai-reviewer[bot]"
    );

    // Confirm native review key was also readable via `instrukt review read`.
    let review_key = format!("pr-review:{review_id}");
    project
        .as_session(&rev)
        .args([
            "review",
            "read",
            "--pull",
            &pr.to_string(),
            "--comment",
            &review_key,
        ])
        .assert()
        .success();
}

// spec: project/instrukt/spec/feature/work/review-conversation UC-CR2
#[test]
fn pre_merge_verdict_revises_replaces_github_status_and_hands_off_to_successor_when_gone() {
    let mut project = Reviewed::opted_in();
    enable_fast_sweep(&project);
    project
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "write")
        .unwrap();

    let head = project.push("feature", "one.txt");
    let pr = project.open("feature", false);

    project.tick();
    assert_eq!(project.rt.started_count(), 1);
    let rev1 = project.rt.native_id("s1");
    let base = project.repo.git(["merge-base", &head, "main"]);

    // Initial approval (v1) + publish.
    project.record(&rev1, &head, "approve").success();
    project.rt.consume("s1");
    project.rt.set_status("s1", "ended ok");
    let t1 = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(2);
    project.tick_at(t1);
    assert_eq!(
        newest_review_status(&project, &head)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into())
    );

    // Mistaken point -> reply leaves standing verdict unchanged.
    let question_id = project
        .github
        .seed_pull_comment(
            REPOSITORY,
            pr,
            "alice",
            "COLLABORATOR",
            "Is that branch guarded against empty input?",
            None,
        )
        .unwrap();
    project
        .as_session(&rev1)
        .args([
            "review",
            "reply",
            "--pull",
            &pr.to_string(),
            "--comment",
            &format!("pr-review-comment:{question_id}"),
            "--body",
            "Checked; that branch is already guarded.",
        ])
        .assert()
        .success();
    assert_eq!(
        newest_review_status(&project, &head)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into())
    );

    // Identical (verdict, report) no-op revision is refused.
    project.record(&rev1, &head, "approve").failure();

    // Valid defect shown -> original reviewer revises to needs_work (v2).
    project
        .as_session(&rev1)
        .args([
            "review",
            "record",
            "--head",
            &head,
            "--base",
            &base,
            "--verdict",
            "needs_work",
            "--report",
            "-",
        ])
        .write_stdin("# Revised Review\n\nConfirmed defect in error path.\n")
        .assert()
        .success();
    let t2 = t1 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t2);
    assert_eq!(
        newest_review_status(&project, &head)
            .unwrap()
            .map(|(s, _)| s),
        Some("failure".into()),
        "revised needs-work verdict must replace prior approving commit status"
    );
    let bot_reviews: Vec<_> = project
        .github
        .reviews(REPOSITORY, pr)
        .unwrap()
        .into_iter()
        .filter(|r| r["user"]["login"] == "instruktai-reviewer[bot]")
        .collect();
    assert_eq!(
        bot_reviews.last().and_then(|r| r["state"].as_str()),
        Some("CHANGES_REQUESTED")
    );

    // Another session cannot revise while original reviewer s1 is still Held.
    project.rt.open_session_in("other-rev", project.root());
    project
        .as_session(&project.rt.native_id("other-rev"))
        .args([
            "review",
            "record",
            "--head",
            &head,
            "--base",
            &base,
            "--verdict",
            "approve",
            "--report",
            "-",
        ])
        .write_stdin("# Premature takeover\n")
        .assert()
        .failure();

    // Archive s1 (NotHeld) and post collaborator follow-up review -> runner activates successor.
    project.rt.archive("s1");
    project
        .github
        .seed_review(
            REPOSITORY,
            pr,
            "alice",
            "COMMENTED",
            "Actually we verified the invariant holds after all.",
        )
        .unwrap();
    let t3 = t2 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t3);
    assert_eq!(
        logged_events(&project, "runner.review_successor_needed").len(),
        1,
        "archived reviewer must route to runner.review_successor_needed"
    );
    assert!(
        project.rt.started_count() >= 3,
        "successor review-commits session must start on review_successor_needed"
    );

    // Successor session records revised approval (v3).
    let successor = project.rt.native_id("s2");
    project
        .as_session(&successor)
        .args([
            "review",
            "record",
            "--head",
            &head,
            "--base",
            &base,
            "--verdict",
            "approve",
            "--report",
            "-",
        ])
        .write_stdin("# Successor Review\n\nInvariant confirmed; approving.\n")
        .assert()
        .success();
    let t4 = t3 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t4);
    assert_eq!(
        newest_review_status(&project, &head)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into())
    );

    // Once head reaches canonical main, further revision is refused.
    project.repo.git(["merge", "--ff-only", &head]);
    project.repo.git(["push", "--quiet", "origin", "main"]);
    project
        .as_session(&successor)
        .args([
            "review",
            "record",
            "--head",
            &head,
            "--base",
            &base,
            "--verdict",
            "needs_work",
            "--report",
            "-",
        ])
        .write_stdin("# Post-merge revision\n")
        .assert()
        .failure();
}

// spec: project/instrukt/spec/feature/work/review-conversation UC-CR3
#[test]
fn owner_involvement_or_ask_owner_holds_until_owner_approves_or_carries_while_uninvolved_approves_solo()
 {
    let mut project = Reviewed::opted_in();
    enable_fast_sweep(&project);
    patch_project(&project, "github: {approvers: [owner1]}").unwrap();
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner1", "admin")
        .unwrap()
        .set_collaborator_permission(REPOSITORY, "dev", "write")
        .unwrap();

    // 1. Uninvolved PR approves solo -> status is immediately `success`.
    let solo_head = project.push("solo", "solo.txt");
    let _solo_pr = project.open("solo", false);
    project.tick();
    let rev_solo = project.rt.native_id("s1");
    project.record(&rev_solo, &solo_head, "approve").success();
    project.rt.consume("s1");
    project.rt.set_status("s1", "ended ok");
    let t1 = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(2);
    project.tick_at(t1);
    assert_eq!(
        newest_review_status(&project, &solo_head)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into()),
        "uninvolved PR approves by reviewer alone"
    );

    // 2. Involved PR: reviewer approves, then owner comments -> status flips to `pending`.
    let gated_head = project.push("gated", "gated.txt");
    let gated_pr = project.open("gated", false);
    let t2 = t1 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t2);
    let rev_gated = project.rt.native_id("s2");
    project.record(&rev_gated, &gated_head, "approve").success();
    project.rt.consume("s2");
    project.rt.set_status("s2", "ended ok");
    let t3 = t2 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t3);
    assert_eq!(
        newest_review_status(&project, &gated_head)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into())
    );

    project
        .github
        .seed_review(
            REPOSITORY,
            gated_pr,
            "owner1",
            "COMMENTED",
            "Wait — let me double-check the migration risk here.",
        )
        .unwrap();
    let t4 = t3 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t4);
    assert_eq!(
        newest_review_status(&project, &gated_head)
            .unwrap()
            .map(|(s, _)| s),
        Some("pending".into()),
        "owner involvement must hold status at pending awaiting owner approval"
    );

    // Native owner APPROVED review releases gate -> status flips to `success`.
    project
        .github
        .seed_review(REPOSITORY, gated_pr, "owner1", "APPROVED", "")
        .unwrap();
    let t5 = t4 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t5);
    assert_eq!(
        newest_review_status(&project, &gated_head)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into()),
        "owner native APPROVED review must release owner gate"
    );

    // Minor follow-up push on same PR: approved by reviewer -> held at pending until
    // reviewer carries owner's prior approval with `--carry-from`.
    let gated_head2 = project.push("gated", "gated-typo.txt");
    project
        .record(&rev_gated, &gated_head2, "approve")
        .success();
    let t6 = t5 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t6);
    assert_eq!(
        newest_review_status(&project, &gated_head2)
            .unwrap()
            .map(|(s, _)| s),
        Some("pending".into())
    );
    project
        .as_session(&rev_gated)
        .args([
            "review",
            "owner-approve",
            "--pull",
            &gated_pr.to_string(),
            "--head",
            &gated_head2,
            "--carry-from",
            &gated_head,
        ])
        .assert()
        .success();
    let t7 = t6 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t7);
    assert_eq!(
        newest_review_status(&project, &gated_head2)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into()),
        "carried owner approval must release owner gate on new head"
    );

    // 3. Owner's own PR + `--ask-owner` -> verbal `--comment` approval releases gate.
    let own_head = project.push("owner-pr", "own.txt");
    let own_pr = project
        .github
        .seed_pull(
            REPOSITORY,
            PullSeed {
                title: "Owner change".into(),
                head: "owner-pr".into(),
                base: "main".into(),
                draft: false,
                login: Some("owner1".into()),
                association: Some("OWNER".into()),
                fork: None,
            },
        )
        .unwrap();
    let t8 = t7 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t8);
    let rev_own = project.rt.native_id("s3");
    project.record(&rev_own, &own_head, "approve").success();
    project
        .as_session(&rev_own)
        .args([
            "review",
            "reply",
            "--pull",
            &own_pr.to_string(),
            "--body",
            "Please confirm this rollout trade-off.",
            "--ask-owner",
        ])
        .assert()
        .success();
    let t9 = t8 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t9);
    assert_eq!(
        newest_review_status(&project, &own_head)
            .unwrap()
            .map(|(s, _)| s),
        Some("pending".into()),
        "--ask-owner must engage owner gate"
    );

    let owner_comment_id = project
        .github
        .seed_comment(
            REPOSITORY,
            own_pr,
            "owner1",
            "OWNER",
            "@instruktai-reviewer Confirmed, ship it.",
        )
        .unwrap();
    let comment_key = format!("issue-comment:{owner_comment_id}");
    project
        .as_session(&rev_own)
        .args([
            "review",
            "owner-approve",
            "--pull",
            &own_pr.to_string(),
            "--head",
            &own_head,
            "--comment",
            &comment_key,
        ])
        .assert()
        .success();
    let t10 = t9 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t10);
    assert_eq!(
        newest_review_status(&project, &own_head)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into()),
        "verbal owner approval on owner's own PR must release owner gate"
    );
}

// spec: project/instrukt/spec/feature/work/review-conversation UC-CR5
#[test]
fn owner_approval_setting_holds_approved_pr_head_at_pending_without_affecting_needs_work() {
    let mut project = Reviewed::opted_in();
    enable_fast_sweep(&project);
    patch_project(
        &project,
        "github: {approvers: [owner1]}\nreview: {automatic: true, owner_approval: true}",
    )
    .unwrap();
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner1", "admin")
        .unwrap();

    let head1 = project.push("feature", "one.txt");
    let pr = project.open("feature", false);

    project.tick();
    let rev = project.rt.native_id("s1");

    // Needs-work round is unaffected by `review.owner_approval: true`.
    project.record(&rev, &head1, "needs_work").success();
    project.rt.consume("s1");
    project.rt.set_status("s1", "ended ok");
    let t1 = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(2);
    project.tick_at(t1);
    assert_eq!(
        newest_review_status(&project, &head1)
            .unwrap()
            .map(|(s, _)| s),
        Some("failure".into())
    );

    // Approved head on PR is held at `pending` even with zero owner comments.
    let head2 = project.push("feature", "two.txt");
    project.record(&rev, &head2, "approve").success();
    let t2 = t1 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t2);
    let status_after_t2 = newest_review_status(&project, &head2).unwrap();
    assert_eq!(
        status_after_t2.as_ref().map(|(s, _)| s.as_str()),
        Some("pending"),
        "review.owner_approval: true must hold approved PR head at pending"
    );
    let rendered_status = status_after_t2
        .as_ref()
        .map(|(state, desc)| format!("{state}: {desc}"))
        .unwrap_or_default();
    insta::assert_snapshot!(
        "coreview-owner-approval-pending-status",
        normalize_coreview(&project, &rendered_status)
    );
    let status_count_after_t2 = project.github.statuses(REPOSITORY, &head2).unwrap().len();

    // Repeated tick while unanswered is idempotent (no duplicate status POST).
    let t3 = t2 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t3);
    assert_eq!(
        project.github.statuses(REPOSITORY, &head2).unwrap().len(),
        status_count_after_t2,
        "pending owner-gate status must be idempotent across ticks"
    );

    // Owner approves -> transitions to `success`.
    project
        .github
        .seed_review(REPOSITORY, pr, "owner1", "APPROVED", "")
        .unwrap();
    let t4 = t3 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t4);
    assert_eq!(
        newest_review_status(&project, &head2)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into())
    );
}

#[test]
fn successor_input_is_never_redelivered_after_merge_while_new_pre_merge_input_reaches_successor_once()
 {
    let mut project = Reviewed::opted_in();
    enable_fast_sweep(&project);
    project
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "write")
        .unwrap();

    let base = project.repo.head();
    let head = project.push("feature", "one.txt");
    let pr = project.open("feature", false);

    // Original reviewer approves and publishes `success`.
    project.tick();
    let rev1 = project.rt.native_id("s1");
    project.record(&rev1, &head, "approve").success();
    project.rt.consume("s1");
    project.rt.set_status("s1", "ended ok");

    let t1 = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(2);
    project.tick_at(t1);
    assert_eq!(
        newest_review_status(&project, &head)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into())
    );

    // Archive original reviewer and post inline comment K1 -> successor s2 starts with K1.
    project.rt.archive("s1");
    let k1_id = project
        .github
        .seed_pull_comment(
            REPOSITORY,
            pr,
            "alice",
            "COLLABORATOR",
            "Please double-check this boundary condition.",
            None,
        )
        .unwrap();
    let k1 = format!("pr-review-comment:{k1_id}");

    let t2 = t1 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t2);
    let successor_events = logged_events(&project, "runner.review_successor_needed");
    assert_eq!(successor_events.len(), 1);
    assert_eq!(
        successor_events[0]["comment_key"].as_str(),
        Some(k1.as_str())
    );
    assert!(logged_events(&project, "runner.review_input_received").is_empty());

    // Successor s2 records a revised verdict and settles; subsequent tick emits nothing.
    let successor = project.rt.native_id("s2");
    project
        .as_session(&successor)
        .args([
            "review",
            "record",
            "--head",
            &head,
            "--base",
            &base,
            "--verdict",
            "needs_work",
            "--report",
            "-",
        ])
        .write_stdin("# Successor finding\n\nNeeds work on boundary.\n")
        .assert()
        .success();
    project.rt.consume("s2");
    project.rt.set_status("s2", "ended ok");

    let t3 = t2 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t3);
    assert!(logged_events(&project, "runner.review_input_received").is_empty());
    let s2_sends_before_k2 = project.rt.sent_count("s2");

    // A genuinely new unhanded inline comment K2 before merge reaches successor s2 once.
    let k2_id = project
        .github
        .seed_pull_comment(
            REPOSITORY,
            pr,
            "alice",
            "COLLABORATOR",
            "Actually we verified the boundary is safe after all.",
            None,
        )
        .unwrap();
    let k2 = format!("pr-review-comment:{k2_id}");

    let t4 = t3 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t4);
    let received_after_k2 = logged_events(&project, "runner.review_input_received");
    assert_eq!(received_after_k2.len(), 1);
    assert_eq!(
        received_after_k2[0]["comment_key"].as_str(),
        Some(k2.as_str())
    );
    assert_eq!(project.rt.sent_count("s2"), s2_sends_before_k2 + 1);

    // Successor s2 approves; fast-forward canonical main to head; run two ticks.
    project
        .as_session(&successor)
        .args([
            "review",
            "record",
            "--head",
            &head,
            "--base",
            &base,
            "--verdict",
            "approve",
            "--report",
            "-",
        ])
        .write_stdin("# Successor approval\n\nBoundary verified; approving.\n")
        .assert()
        .success();
    let t5 = t4 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t5);
    assert_eq!(
        newest_review_status(&project, &head)
            .unwrap()
            .map(|(s, _)| s),
        Some("success".into())
    );

    project.repo.git(["merge", "--ff-only", &head]);
    project.repo.git(["push", "--quiet", "origin", "main"]);
    let s2_sends_before_merge_ticks = project.rt.sent_count("s2");

    let t6 = t5 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t6);
    let t7 = t6 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t7);

    // Neither K1 nor K2 is redelivered after merge, and s2 receives zero post-merge deliveries.
    assert_eq!(
        logged_events(&project, "runner.review_successor_needed").len(),
        1
    );
    let received_after_merge = logged_events(&project, "runner.review_input_received");
    assert_eq!(
        received_after_merge.len(),
        1,
        "post-merge ticks must not redeliver K1 or K2 to successor: {received_after_merge:?}"
    );
    assert_eq!(
        received_after_merge[0]["comment_key"].as_str(),
        Some(k2.as_str())
    );
    assert_eq!(project.rt.sent_count("s2"), s2_sends_before_merge_ticks);

    // A comment posted after the head has already reached canonical main produces no delivery.
    project
        .github
        .seed_pull_comment(
            REPOSITORY,
            pr,
            "alice",
            "COLLABORATOR",
            "Post-merge note on already-landed head.",
            None,
        )
        .unwrap();
    let t8 = t7 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t8);
    assert_eq!(
        logged_events(&project, "runner.review_input_received").len(),
        1
    );
    assert_eq!(
        logged_events(&project, "runner.review_successor_needed").len(),
        1
    );
    assert_eq!(project.rt.sent_count("s2"), s2_sends_before_merge_ticks);
}

#[test]
fn pull_request_review_comment_notice_reads_coreview_only_for_named_pr()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::fixtures::documented::sync;
    use crate::fixtures::webhooks as hooks;

    let mut project = Reviewed::opted_in();
    project
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "write")
        .unwrap();

    let home = instrukt_core::home::Home::at_user_home(project.env.home().to_path_buf());
    instrukt_core::config::set_secret(&home, "GH_HOOK", hooks::SECRET)?;
    let proj_yaml = project.root().join("instrukt.yaml");
    let mut text = std::fs::read_to_string(&proj_yaml)?;
    text.push_str("webhooks:\n  github:\n    verify: github\n    secret: '${GH_HOOK}'\n");
    std::fs::write(&proj_yaml, text)?;
    project.repo.commit("config: add github webhook");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    project
        .github
        .set_branch(REPOSITORY, "main", &project.repo.head())
        .unwrap();
    sync(&project.env, &project.repo);

    // Seed two ready PRs and settle both reviews on the initial sweep.
    let head1 = project.push("feature-1", "one.txt");
    let pr1 = project.open("feature-1", false);
    let head2 = project.push("feature-2", "two.txt");
    let pr2 = project.open("feature-2", false);

    let t0: jiff::Timestamp = "2030-03-05T12:00:00Z".parse()?;
    project.tick_at(t0);
    assert_eq!(project.rt.started_count(), 2);
    let rev1 = project.rt.native_id("s1");
    let rev2 = project.rt.native_id("s2");
    project.record(&rev1, &head1, "approve").success();
    project.record(&rev2, &head2, "approve").success();
    project.rt.consume("s1");
    project.rt.consume("s2");
    project.rt.set_status("s1", "ended ok");
    project.rt.set_status("s2", "ended ok");

    // Publish both verdicts between sweeps (from cached pages).
    let t1 = t0 + jiff::SignedDuration::from_mins(1);
    project.tick_at(t1);

    let machine = instrukt_core::machine::machine_id(&home)?
        .as_str()
        .to_owned();
    let receiver = hooks::Receiver::start_for_env(&project.env, &machine, false);

    // Collaborator posts an inline review comment on PR 1 ONLY and GitHub sends
    // `pull_request_review_comment` naming PR 1.
    project
        .github
        .seed_pull_comment(
            REPOSITORY,
            pr1,
            "alice",
            "COLLABORATOR",
            "Can we simplify this branch?",
            None,
        )
        .unwrap();
    let payload = serde_json::json!({
        "action": "created",
        "repository": {"full_name": REPOSITORY},
        "pull_request": {"number": pr1},
        "comment": {"id": 9001}
    });
    let bytes = serde_json::to_vec(&payload)?;
    let sig = hooks::signature(&bytes, hooks::SECRET);
    let (status, body) = receiver.request(
        "POST",
        "/hooks/inbound/project/demo/github",
        &bytes,
        &[
            ("X-Hub-Signature-256", &sig),
            ("X-GitHub-Event", "pull_request_review_comment"),
        ],
    );
    assert_eq!(status, 202, "webhook rejected ({status}): {body}");

    let coreview_caller_charged = |p: &Reviewed, at: jiff::Timestamp| -> anyhow::Result<u64> {
        let out = p
            .env
            .instrukt(p.repo.path())
            .env("INSTRUKT_NOW", at.to_string())
            .args(["status", "--json"])
            .assert()
            .success();
        let report: serde_json::Value = serde_json::from_slice(&out.get_output().stdout)?;
        let count = report["outside_calls"]["services"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["service"].as_str() == Some("github"))
            .flat_map(|s| s["top_callers"].as_array().into_iter().flatten())
            .filter(|c| c["caller"].as_str() == Some("runner.review.observe"))
            .filter_map(|c| c["charged"].as_u64())
            .sum();
        Ok(count)
    };

    let t_notice = t1 + jiff::SignedDuration::from_mins(1);
    let reqs_before = project.github.requests().unwrap().len();
    let coreview_before = coreview_caller_charged(&project, t_notice)?;

    // Tick between sweeps (+2m): co-review reads ONLY PR 1, never sibling PR 2.
    project.tick_at(t_notice);

    assert_eq!(
        logged_events(&project, "runner.review_input_received").len(),
        1,
        "PR 1 co-review input must wake its reviewer immediately on notice"
    );
    let new_reqs = &project.github.requests().unwrap()[reqs_before..];
    let pr1_coreview_reads: Vec<_> = new_reqs
        .iter()
        .filter(|r| {
            r.app_login == Some("instruktai[bot]")
                && r.method == "GET"
                && (r.path == format!("/repos/{REPOSITORY}/pulls/{pr1}/comments")
                    || r.path == format!("/repos/{REPOSITORY}/issues/{pr1}/comments")
                    || r.path == format!("/repos/{REPOSITORY}/pulls/{pr1}/reviews"))
        })
        .collect();
    let pr2_coreview_reads: Vec<_> = new_reqs
        .iter()
        .filter(|r| {
            r.method == "GET"
                && (r.path == format!("/repos/{REPOSITORY}/pulls/{pr2}/comments")
                    || r.path == format!("/repos/{REPOSITORY}/issues/{pr2}/comments")
                    || r.path == format!("/repos/{REPOSITORY}/pulls/{pr2}/reviews"))
        })
        .collect();
    assert_eq!(
        pr1_coreview_reads.len(),
        3,
        "PR 1 notice must read all 3 co-review surfaces once (reviews, review comments, issue comments): {new_reqs:?}"
    );
    assert!(
        pr2_coreview_reads.is_empty(),
        "sibling PR 2 must NOT have any co-review surface read on PR 1 notice: {pr2_coreview_reads:?}"
    );
    let expected_pr1_charged = u64::try_from(
        new_reqs
            .iter()
            .filter(|r| r.app_login == Some("instruktai[bot]") && r.status != 304)
            .filter(|r| {
                r.repository_path(REPOSITORY)
                    .is_some_and(|path| match path.as_slice() {
                        ["pulls" | "issues", number, ..] => number.parse::<u64>() == Ok(pr1),
                        ["collaborators", _, "permission"] => true,
                        _ => false,
                    })
                    || (r.path == "/graphql"
                        && r.json()["variables"]
                            .as_object()
                            .is_some_and(|vars| !vars.is_empty()))
            })
            .count(),
    )?;
    let coreview_after = coreview_caller_charged(&project, t_notice)?;
    assert_eq!(
        coreview_after - coreview_before,
        expected_pr1_charged,
        "instrukt status --json must record exact charged runner.review.observe calls for PR 1 ({expected_pr1_charged}): {new_reqs:?}"
    );
    Ok(())
}
