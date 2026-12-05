//! `project/instrukt/spec/feature/runner/requested-review`: an authoring
//! session asks for the independent review of an exact committed worktree
//! head by naming its coordinates only. `instrukt review start` emits
//! `runner.review_requested`, standard standing delivery routes it to the
//! branch's `commit-reviewer` session, and `review-delivery` returns recorded
//! `runner.review_recorded` verdicts to the asking session.
#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use instrukt_runner::events::{Event, EventRef, ReferenceKind, RequestedReviewKind};
use instrukt_runner::interfaces::HeadVerdictValue;
use instrukt_runner::requested_review::Kind;

use crate::fixtures::reviewed::Reviewed;

#[derive(serde::Deserialize)]
struct AskJsonReply {
    event_id: String,
    kind: String,
    subject: String,
    repeated: bool,
}

fn branch_subject(branch: &str) -> String {
    EventRef::new(
        ReferenceKind::RepositoryRef,
        &format!("demo/refs/heads/{branch}"),
    )
    .unwrap()
    .to_string()
}

fn stderr(assert: &assert_cmd::assert::Assert) -> String {
    String::from_utf8(assert.get_output().stderr.clone()).unwrap()
}

fn stdout(assert: &assert_cmd::assert::Assert) -> String {
    String::from_utf8(assert.get_output().stdout.clone()).unwrap()
}

/// Parses every JSON event envelope delivered in `log` (the line immediately
/// following `Untrusted event data follows (JSON envelope):`).
fn delivered_envelopes(log: &str) -> Vec<serde_json::Value> {
    let mut envelopes = Vec::new();
    let mut next_is_envelope = false;
    for line in log.lines() {
        if next_is_envelope {
            envelopes.push(serde_json::from_str(line).unwrap());
            next_is_envelope = false;
        } else if line == "Untrusted event data follows (JSON envelope):" {
            next_is_envelope = true;
        }
    }
    envelopes
}

fn redact_ids(text: &str, ids: &[(&str, &str)]) -> String {
    let mut text = text.to_owned();
    for (id, label) in ids {
        text = text.replace(id, label);
    }
    text
}

// spec: project/instrukt/spec/feature/runner/requested-review UC-RQ1
#[test]
fn committed_work_is_reviewed_from_its_coordinates_alone() {
    let project = Reviewed::new();
    let (worktree, head) = project.worktree("demo-feature", "feature", "one.txt");
    let base = project.repo.git(["merge-base", &head, "main"]);
    let report = project.report("one.md", None);
    let commits = [(head.as_str(), "HEAD"), (base.as_str(), "BASE")];

    let asked = project
        .ask(&worktree, "feature", &head, &report, &[])
        .success();
    let asked_json = project
        .ask(&worktree, "feature", &head, &report, &["--json"])
        .success();
    let reply: AskJsonReply = serde_json::from_str(&stdout(&asked_json)).unwrap();
    assert_eq!(reply.kind, Kind::Review.as_str());
    assert_eq!(reply.subject, branch_subject("feature"));
    assert!(reply.repeated, "repeating the identical ask deduplicates");

    project.tick();
    assert_eq!(
        project.rt.started_count(),
        1,
        "one standing reviewer is started"
    );
    assert_eq!(
        project.rt.folder("s1"),
        std::fs::canonicalize(project.repo.path()).unwrap(),
        "the standing commit-reviewer runs in the registered checkout"
    );

    let reply_text = redact_ids(
        &project.redact(&stdout(&asked), &commits, &[]),
        &[(&reply.event_id, "[EVENT-1]")],
    );
    insta::assert_snapshot!("requested-review-reply", reply_text);

    let opening_envelopes = delivered_envelopes(&project.rt.opening("s1"));
    assert_eq!(opening_envelopes.len(), 1);
    let env = &opening_envelopes[0];
    assert_eq!(env["type"], Event::REVIEW_REQUESTED);
    assert_eq!(env["subject"], branch_subject("feature"));
    assert_eq!(env["data"]["kind"], RequestedReviewKind::Review.as_str());
    assert_eq!(env["data"]["head"], head);
    assert_eq!(env["data"]["base"], base);
    assert_eq!(env["data"]["report"], report.to_str().unwrap());

    project.tick();
    assert_eq!(
        (project.rt.started_count(), project.rt.sent_count("s1")),
        (1, 0),
        "repeating the identical ask starts or sends nothing new"
    );

    std::fs::write(worktree.join("scratch.txt"), "draft\n").unwrap();
    let dirty = project
        .ask(&worktree, "feature", &head, &report, &[])
        .failure();
    insta::assert_snapshot!(
        "requested-review-dirty-worktree",
        project.redact(&stderr(&dirty), &commits, &[])
    );
    std::fs::remove_file(worktree.join("scratch.txt")).unwrap();

    let moved = project.commit_in(&worktree, "two.txt");
    let stale = project
        .ask(&worktree, "feature", &head, &report, &[])
        .failure();
    insta::assert_snapshot!(
        "requested-review-branch-moved",
        project.redact(
            &stderr(&stale),
            &[(moved.as_str(), "MOVED"), (head.as_str(), "HEAD")],
            &[]
        )
    );
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        1,
        "a refused ask starts no reviewer"
    );
}

// spec: project/instrukt/spec/feature/runner/requested-review UC-RQ2
#[test]
fn findings_on_an_unchanged_head_are_disputed_with_the_reviewer_that_recorded_them() {
    let project = Reviewed::new();
    let (worktree, head) = project.worktree("demo-feature", "feature", "one.txt");
    let base = project.repo.git(["merge-base", &head, "main"]);
    let report = project.report("one.md", None);
    project
        .ask(&worktree, "feature", &head, &report, &[])
        .success();
    project.tick();
    let reviewer = project.rt.native_id("s1");
    project
        .record(&reviewer, &head, HeadVerdictValue::NeedsWork.as_str())
        .success();
    project.rt.consume("s1");
    project.rt.set_status("s1", "ended ok");

    let prior = project.report("one-findings.md", Some("# Review\n\nVerdict: needs_work\n"));
    let dispositions = project.report("one-dispositions.md", Some("F1: rejected\n"));
    let disputed = project.report("one-dispute.md", None);
    let dispute_args = [
        "--prior-report",
        prior.to_str().unwrap(),
        "--disposition",
        dispositions.to_str().unwrap(),
        "--json",
    ];
    let first_dispute = project
        .ask(&worktree, "feature", &head, &disputed, &dispute_args)
        .success();
    let first_dispute_reply: AskJsonReply = serde_json::from_str(&stdout(&first_dispute)).unwrap();
    assert!(!first_dispute_reply.repeated);
    let duplicate_dispute = project
        .ask(&worktree, "feature", &head, &disputed, &dispute_args)
        .success();
    let duplicate_dispute_reply: AskJsonReply =
        serde_json::from_str(&stdout(&duplicate_dispute)).unwrap();
    assert!(
        duplicate_dispute_reply.repeated,
        "retrying the identical dispute of v1 deduplicates"
    );
    assert_eq!(
        duplicate_dispute_reply.event_id,
        first_dispute_reply.event_id
    );

    project.tick();
    assert_eq!(
        (project.rt.started_count(), project.rt.sent_count("s1")),
        (1, 1),
        "the dispute is delivered once to the standing reviewer that recorded the verdict"
    );
    let dispute_envelopes = delivered_envelopes(&project.rt.sent("s1", 1));
    assert_eq!(dispute_envelopes.len(), 1);
    let dispute_env = &dispute_envelopes[0];
    assert_eq!(dispute_env["type"], Event::REVIEW_REQUESTED);
    assert_eq!(
        dispute_env["data"]["kind"],
        RequestedReviewKind::Dispute.as_str()
    );
    assert_eq!(dispute_env["data"]["head"], head);
    assert_eq!(dispute_env["data"]["base"], base);
    assert_eq!(dispute_env["data"]["challenged_version"], 1);
    assert_eq!(dispute_env["data"]["prior_report"], prior.to_str().unwrap());
    assert_eq!(
        dispute_env["data"]["disposition"],
        dispositions.to_str().unwrap()
    );
    project.rt.consume("s1");
    project.rt.set_status("s1", "ended ok");

    // Reviewer records a revised v2 `needs_work` verdict on the unchanged head:
    // disputing v2 at the identical file paths emits a distinct occurrence and reaches s1.
    project
        .record(&reviewer, &head, HeadVerdictValue::NeedsWork.as_str())
        .success();
    let second_dispute = project
        .ask(&worktree, "feature", &head, &disputed, &dispute_args)
        .success();
    let second_dispute_reply: AskJsonReply =
        serde_json::from_str(&stdout(&second_dispute)).unwrap();
    assert!(
        !second_dispute_reply.repeated,
        "disputing newly recorded v2 at the same paths must not deduplicate against v1"
    );
    assert_ne!(second_dispute_reply.event_id, first_dispute_reply.event_id);
    project.tick();
    assert_eq!(
        (project.rt.started_count(), project.rt.sent_count("s1")),
        (1, 2),
        "repeat dispute of v2 is delivered to the same continuing reviewer"
    );
    let second_dispute_envelopes = delivered_envelopes(&project.rt.sent("s1", 2));
    assert_eq!(second_dispute_envelopes.len(), 1);
    assert_eq!(second_dispute_envelopes[0]["data"]["challenged_version"], 2);
    project.rt.consume("s1");
    project.rt.set_status("s1", "ended ok");

    // Rename the branch in the worktree before committing the fix: re-review
    // naming --prior-report still routes to the continuing reviewer s1 on its
    // original standing subject rather than starting a fresh reviewer.
    project
        .env
        .git(&worktree, ["branch", "-m", "feature-renamed"]);
    let fixed = project.commit_in(&worktree, "fix.txt");
    let rereview = project
        .ask(
            &worktree,
            "feature-renamed",
            &fixed,
            &project.report("fix.md", None),
            &["--prior-report", prior.to_str().unwrap(), "--json"],
        )
        .success();
    let rereview_reply: AskJsonReply = serde_json::from_str(&stdout(&rereview)).unwrap();
    assert_eq!(rereview_reply.kind, Kind::ReReview.as_str());
    assert_eq!(
        rereview_reply.subject,
        branch_subject("feature"),
        "re-review preserves the continuing reviewer's standing subject across branch rename"
    );
    project.tick();
    assert_eq!(
        (project.rt.started_count(), project.rt.sent_count("s1")),
        (1, 3),
        "the fixing commit on the renamed branch is delivered to the continuing reviewer"
    );
    let rereview_envelopes = delivered_envelopes(&project.rt.sent("s1", 3));
    assert_eq!(rereview_envelopes.len(), 1);
    let rereview_env = &rereview_envelopes[0];
    assert_eq!(rereview_env["type"], Event::REVIEW_REQUESTED);
    assert_eq!(rereview_env["subject"], branch_subject("feature"));
    assert_eq!(
        rereview_env["data"]["kind"],
        RequestedReviewKind::ReReview.as_str()
    );
    assert_eq!(rereview_env["data"]["branch"], "feature-renamed");
    assert_eq!(rereview_env["data"]["head"], fixed);
    assert_eq!(
        rereview_env["data"]["prior_report"],
        prior.to_str().unwrap()
    );
    project.rt.consume("s1");
    project.rt.set_status("s1", "ended ok");

    // Archive the recording reviewer: a re-review of a fixing head rolls over to a fresh standing reviewer.
    project.rt.archive("s1");
    let fixed2 = project.commit_in(&worktree, "fix2.txt");
    let fresh = project
        .ask(
            &worktree,
            "feature-renamed",
            &fixed2,
            &project.report("fix2.md", None),
            &["--prior-report", prior.to_str().unwrap(), "--json"],
        )
        .success();
    let fresh_reply: AskJsonReply = serde_json::from_str(&stdout(&fresh)).unwrap();
    assert_eq!(fresh_reply.kind, Kind::ReReview.as_str());
    assert_eq!(
        fresh_reply.subject,
        branch_subject("feature-renamed"),
        "archived continuing reviewer falls back to the current branch subject"
    );
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        2,
        "an archived standing reviewer rolls over to a fresh reviewer for the fixing head"
    );

    // Record needs_work on fixed2 by s2, archive s2, and verify dispute refuses fail-closed.
    let reviewer2 = project.rt.native_id("s2");
    project
        .record(&reviewer2, &fixed2, HeadVerdictValue::NeedsWork.as_str())
        .success();
    project.rt.archive("s2");
    let refused_dispute = project
        .ask(
            &worktree,
            "feature-renamed",
            &fixed2,
            &project.report("fix2-dispute.md", None),
            &[
                "--prior-report",
                prior.to_str().unwrap(),
                "--disposition",
                dispositions.to_str().unwrap(),
            ],
        )
        .failure();
    insta::assert_snapshot!(
        "requested-review-dispute-archived-reviewer",
        project.redact(
            &stderr(&refused_dispute),
            &[(fixed2.as_str(), "FIXED2")],
            &["s2"]
        )
    );
}

// spec: project/instrukt/spec/feature/runner/requested-review UC-RQ3
#[test]
fn a_pull_request_head_under_automatic_review_is_not_reviewed_twice() {
    let project = Reviewed::opted_in();
    let (worktree, head) = project.worktree("demo-feature", "feature", "one.txt");
    project.repo.git(["push", "--quiet", "origin", "feature"]);
    project
        .github
        .set_branch(crate::fixtures::reviewed::REPOSITORY, "feature", &head);
    project.open("feature", false);
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        1,
        "automatic review asked for the head"
    );

    let refused = project
        .ask(
            &worktree,
            "feature",
            &head,
            &project.report("one.md", None),
            &[],
        )
        .failure();
    insta::assert_snapshot!(
        "requested-review-request-in-flight",
        project.redact(&stderr(&refused), &[(head.as_str(), "HEAD")], &["s1"])
    );
    assert_eq!(
        project.rt.started_count(),
        1,
        "no second reviewer is started"
    );
}

// spec: project/instrukt/spec/feature/runner/requested-review UC-RQ4
#[test]
fn a_developers_agent_learns_its_reviews_outcome_without_asking() {
    let mut project = Reviewed::new();
    project.rt.open_session("developer-agent");
    let (worktree, head) = project.worktree("demo-feature", "feature", "one.txt");
    let base = project.repo.git(["merge-base", &head, "main"]);
    let report = project.report("one.md", None);
    let commits = [(head.as_str(), "HEAD"), (base.as_str(), "BASE")];

    project
        .ask(&worktree, "feature", &head, &report, &[])
        .success();
    project.tick_at("2026-11-27T09:59:00Z".parse().unwrap());
    assert_eq!(project.rt.started_count(), 2, "developer + one reviewer");
    let reviewer = project.rt.native_id("s2");

    project
        .record_at(
            &reviewer,
            &head,
            HeadVerdictValue::NeedsWork.as_str(),
            Some("2026-11-27T10:00:00Z"),
        )
        .success();
    project.tick_at("2026-11-27T10:01:00Z".parse().unwrap());
    assert_eq!(
        project.rt.message_count("developer-agent"),
        1,
        "first recorded verdict is delivered to the asking session"
    );
    let first_message = project.rt.sent("developer-agent", 0);
    let first_envelopes = delivered_envelopes(&first_message);
    assert_eq!(first_envelopes.len(), 1);
    assert_eq!(first_envelopes[0]["type"], Event::REVIEW_RECORDED);
    assert_eq!(first_envelopes[0]["data"]["head"], head);
    assert_eq!(first_envelopes[0]["data"]["base"], base);
    assert_eq!(
        first_envelopes[0]["data"]["verdict"],
        HeadVerdictValue::NeedsWork.as_str()
    );
    assert_eq!(first_envelopes[0]["data"]["version"], 1);
    let first_id = first_envelopes[0]["id"].as_str().unwrap().to_owned();
    insta::assert_snapshot!(
        "requested-review-outcome-initial",
        redact_ids(
            &project.redact(&first_message, &commits, &["s2"]),
            &[(&first_id, "[EVENT-1]")],
        )
    );

    project.rt.consume("developer-agent");
    project
        .record_at(
            &reviewer,
            &head,
            HeadVerdictValue::Approve.as_str(),
            Some("2026-11-27T10:02:00Z"),
        )
        .success();
    project.tick_at("2026-11-27T10:03:00Z".parse().unwrap());
    assert_eq!(
        project.rt.message_count("developer-agent"),
        2,
        "revised verdict version is delivered to the asking session"
    );
    let second_message = project.rt.sent("developer-agent", 1);
    let second_envelopes = delivered_envelopes(&second_message);
    assert_eq!(second_envelopes.len(), 1);
    assert_eq!(second_envelopes[0]["type"], Event::REVIEW_RECORDED);
    assert_eq!(
        second_envelopes[0]["data"]["verdict"],
        HeadVerdictValue::Approve.as_str()
    );
    assert_eq!(second_envelopes[0]["data"]["version"], 2);
    let second_id = second_envelopes[0]["id"].as_str().unwrap().to_owned();
    insta::assert_snapshot!(
        "requested-review-outcome-revised",
        redact_ids(
            &project.redact(&second_message, &commits, &["s2"]),
            &[(&second_id, "[EVENT-2]")],
        )
    );

    // Archive the asking session before a third verdict version: delivery sets the
    // unowned session-addressed event aside and surfaces it in `events status` under `set_aside`.
    project.rt.consume("developer-agent");
    project.rt.archive("developer-agent");
    project
        .record_at(
            &reviewer,
            &head,
            HeadVerdictValue::NeedsWork.as_str(),
            Some("2026-11-27T10:04:00Z"),
        )
        .success();
    project.tick_at("2026-11-27T10:05:00Z".parse().unwrap());
    let status_out = project
        .env
        .run(project.root(), ["events", "status", "--json"])
        .success();
    let status: serde_json::Value =
        serde_json::from_slice(&status_out.get_output().stdout).unwrap();
    assert!(
        status.get("undeliverable_verdict_notices").is_none(),
        "retired undeliverable_verdict_notices field is gone"
    );
    assert!(
        status["set_aside"]["count"].as_u64().unwrap_or(0) >= 1,
        "dead asking session's unowned event is surfaced under set_aside: {status}"
    );
}
