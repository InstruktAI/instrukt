//! `project/instrukt/spec/feature/work/approvals`: approvals
//! attributed to their observed source and bound to the evidence approved;
//! intent checked by its first other recipient.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use crate::fixtures::work as support;
use support::{Project, REPOSITORY, redact};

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

/// The digest prefix the todo's issue shows beside its open prd gate.
fn shown_prd_prefix(project: &Project) -> String {
    let issue = project.github.issue(REPOSITORY, 1).unwrap();
    let body = issue["body"].as_str().unwrap();
    let line = body
        .lines()
        .find(|l| l.starts_with("**Awaiting approval:** prd"))
        .unwrap();
    line.split('`').nth(1).unwrap().to_owned()
}

// spec: project/instrukt/spec/feature/work/approvals UC-AP1
#[test]
fn an_approval_on_github_applies_to_the_evidence_it_names_attributed_to_the_approver() {
    let project = Project::new();
    project.repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: 6\nproject: demo\nmodules:\n  todos: true\ngithub:\n  repository: {REPOSITORY}\n  approvers: [maintainer]\n"
        ),
    );
    project.create(
        "nested-lists",
        "feature",
        "Keep the depth of nested lists when parsing Markdown.",
    );
    reviewed_prd(&project, "Lists keep their depth through parse and render.");
    assert!(
        project.github.requests().is_empty(),
        "todo commands must not contact GitHub"
    );
    project.tick();
    let earlier = shown_prd_prefix(&project);
    reviewed_prd(
        &project,
        "Lists keep their depth, and numbering restarts per level.",
    );
    project.tick();
    let current = shown_prd_prefix(&project);

    let github = &project.github;
    github.seed_comment(
        REPOSITORY,
        1,
        "maintainer",
        "COLLABORATOR",
        &format!("/instrukt approve prd {earlier}"),
    );
    github.seed_comment(
        REPOSITORY,
        1,
        "passer-by",
        "NONE",
        &format!("/instrukt approve prd {current}"),
    );
    github.seed_comment(
        REPOSITORY,
        1,
        "maintainer",
        "COLLABORATOR",
        &format!("/instrukt approve prd {current}"),
    );
    project.tick();
    let requests_before_show = github.requests().len();
    let shown = project.ok(["show", "nested-lists"]);
    assert_eq!(
        github.requests().len(),
        requests_before_show,
        "todo show must not contact GitHub"
    );
    let answers: Vec<String> = github
        .comments(REPOSITORY, 1)
        .iter()
        .filter(|c| c["user"]["login"] == "instruktai[bot]")
        .filter_map(|c| c["body"].as_str())
        .filter(|b| b.starts_with('@'))
        .map(str::to_owned)
        .collect();

    insta::assert_snapshot!(
        "approved-on-github",
        redact(&format!("{shown}---\n{}", answers.join("\n")))
            .replace(&earlier, "<earlier prefix>")
            .replace(&current, "<current prefix>")
    );
}

// spec: project/instrukt/spec/feature/work/approvals UC-AP1
#[test]
fn an_approval_names_its_source_and_stays_bound_to_the_approved_evidence() {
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
