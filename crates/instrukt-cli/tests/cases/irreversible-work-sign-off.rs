//! `project/instrukt/spec/feature/workflow/irreversible-work-sign-off`: opt-in
//! human sign-off bound to current preparation before an irreversible todo is
//! built or handed off for landing.

use std::path::Path;

use anyhow::{Context, Result};
use instrukt_core::state_db::rusqlite::Connection;

use crate::fixtures::documented;
use crate::fixtures::flavor::{REPOSITORY, Tracked};

fn enable_project_sign_off(tracked: &Tracked) {
    let cfg = tracked.repo.read("instrukt.yaml");
    tracked.repo.write(
        "instrukt.yaml",
        &cfg.replace(
            "workflow: {domain: acme}",
            "workflow: {domain: acme, irreversible_sign_off: true}",
        ),
    );
    tracked.repo.commit("config: enable irreversible sign-off");
    tracked.repo.git(["push", "--quiet", "origin", "main"]);
}

fn prepare_change(tracked: &Tracked, slug: &str, plan: &str) {
    tracked.todo([
        "create",
        slug,
        "Drop deprecated billing columns.",
        "--kind",
        "change",
        "--approved",
    ]);
    tracked.todo(["artifacts", "write", slug, "implementation-plan", plan]);
    tracked.todo([
        "artifacts",
        "write",
        slug,
        "plan-review-findings",
        "Plan reviewed and approved.",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", "plan-reviewer")
        .args([
            "todo",
            "stamp",
            slug,
            "--verdict",
            "approve",
            "--phase",
            "plan_review",
        ])
        .assert()
        .success();
}

fn show_json(tracked: &Tracked, slug: &str) -> Result<serde_json::Value> {
    let out = tracked.todo(["show", slug, "--json"]);
    Ok(serde_json::from_str(&out)?)
}

fn first_issue_number(tracked: &Tracked) -> Result<u64> {
    tracked
        .github
        .issues(REPOSITORY)
        .first()
        .and_then(|issue| issue["number"].as_u64())
        .context("expected reflected issue number")
}

fn issue_labels(tracked: &Tracked, number: u64) -> Result<Vec<String>> {
    let issue = tracked
        .github
        .issue(REPOSITORY, number)
        .context("expected reflected issue")?;
    let labels = issue["labels"]
        .as_array()
        .context("expected labels array")?
        .iter()
        .filter_map(|l| l["name"].as_str().map(str::to_owned))
        .collect();
    Ok(labels)
}

fn issue_body(tracked: &Tracked, number: u64) -> Result<String> {
    let issue = tracked
        .github
        .issue(REPOSITORY, number)
        .context("expected reflected issue")?;
    issue["body"]
        .as_str()
        .map(str::to_owned)
        .context("expected issue body")
}

fn marked_needs_you(tracked: &Tracked, number: u64) -> Result<bool> {
    let issue = tracked
        .github
        .issue(REPOSITORY, number)
        .context("expected reflected issue")?;
    let node = issue["node_id"]
        .as_str()
        .context("expected issue node_id")?;
    let item = tracked
        .github
        .project_items("acme", 1)
        .into_iter()
        .find(|(n, _)| n == node)
        .context("expected board item for reflected issue")?;
    Ok(item
        .1
        .into_iter()
        .any(|(field, value)| field == "Needs you" && value == "Yes"))
}

fn setup_build_workspace(
    tracked: &Tracked,
    slug: &str,
    caller: &str,
    builder_id: &str,
) -> Result<std::path::PathBuf> {
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", caller)
        .args(["todo", "work", slug])
        .assert()
        .success();
    let builder =
        tracked.native_worker(slug, "builder", "acme/procedure/build", caller, builder_id);
    let wt = builder["worktree"]
        .as_str()
        .context("expected builder worktree")?;
    Ok(std::path::PathBuf::from(wt))
}

fn complete_build_review_and_verify(
    tracked: &Tracked,
    slug: &str,
    worktree: &Path,
    caller: &str,
    builder_session: &str,
    reviewer_session: &str,
    file_content: &str,
) -> Result<()> {
    std::fs::create_dir_all(worktree.join("src"))?;
    std::fs::write(worktree.join("src/migration.rs"), file_content)?;
    tracked.env.git(worktree, ["add", "src/migration.rs"]);
    tracked
        .env
        .git(worktree, ["commit", "--quiet", "-m", "feat: add migration"]);
    tracked.env.git(
        worktree,
        ["push", "--quiet", "origin", &format!("HEAD:{slug}/work")],
    );
    tracked.repo.git(["fetch", "--quiet", "origin"]);
    tracked
        .env
        .instrukt(worktree)
        .env("T3CODE_THREAD_ID", builder_session)
        .args(["todo", "stamp", slug, "--build-complete"])
        .assert()
        .success();

    let reviewer = tracked.native_worker(
        slug,
        "build-reviewer",
        "acme/procedure/review-build",
        caller,
        reviewer_session,
    );
    let reviewer_wt = reviewer["worktree"]
        .as_str()
        .context("expected reviewer worktree")?;
    tracked.todo([
        "artifacts",
        "write",
        slug,
        "review-findings",
        "Build review approved.",
    ]);
    tracked
        .env
        .instrukt(Path::new(reviewer_wt))
        .env("T3CODE_THREAD_ID", reviewer_session)
        .args([
            "todo",
            "stamp",
            slug,
            "--verdict",
            "approve",
            "--phase",
            "build_review",
        ])
        .assert()
        .success();
    tracked.todo([
        "artifacts",
        "write",
        slug,
        "verification-findings",
        "Tier 0: migration schema checked.",
    ]);
    tracked
        .env
        .instrukt(worktree)
        .env("T3CODE_THREAD_ID", caller)
        .args(["todo", "stamp", slug, "--verification", "tier_0_skip"])
        .assert()
        .success();
    Ok(())
}

// spec: project/instrukt/spec/feature/workflow/irreversible-work-sign-off UC-IS1
#[test]
fn irreversible_work_waits_for_human_sign_off_and_re_gates_on_prep_revision() -> Result<()> {
    let tracked = Tracked::without_nats(true);
    enable_project_sign_off(&tracked);

    prepare_change(
        &tracked,
        "drop-legacy",
        "Plan v1: drop legacy billing table.",
    );
    tracked.todo([
        "stamp",
        "drop-legacy",
        "--irreversible",
        "true",
        "--reason",
        "drops legacy billing table permanently",
    ]);

    // Runner tick reflects the waiting state without dispatching build.
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);

    let ledger_before = show_json(&tracked, "drop-legacy")?;
    assert_eq!(
        ledger_before["ledger"]["irreversibility"]["irreversible"],
        true
    );
    assert_eq!(
        ledger_before["ledger"]["gates"]["irreversibility_sign_off"]["status"],
        "pending"
    );

    let issue_num = first_issue_number(&tracked)?;
    assert!(issue_labels(&tracked, issue_num)?.contains(&"needs-sign-off".to_owned()));
    assert!(marked_needs_you(&tracked, issue_num)?);
    insta::assert_snapshot!(
        crate::fixtures::work::redact(&issue_body(&tracked, issue_num)?),
        @"
    <!-- instrukt:todo:<id 1> -->
    **Kind:** change · **Status:** active
    **Awaiting approval:** irreversibility `1e3fa66ef86e`

    ## Intent

    Drop deprecated billing columns.
    "
    );

    // Build start is refused until human sign-off is recorded.
    let worktree = setup_build_workspace(&tracked, "drop-legacy", "lead", "b1")?;
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "b1")
        .args(["todo", "stamp", "drop-legacy", "--build-started"])
        .assert()
        .failure();

    // Human records sign-off bound to current preparation.
    tracked.todo([
        "stamp",
        "drop-legacy",
        "--irreversible-sign-off",
        "--by",
        "human",
        "--session",
        "thread-host:thread-9",
    ]);

    let ledger_signed = show_json(&tracked, "drop-legacy")?;
    assert_eq!(
        ledger_signed["ledger"]["gates"]["irreversibility_sign_off"]["status"],
        "approved"
    );
    assert_eq!(
        ledger_signed["ledger"]["gates"]["irreversibility_sign_off"]["by"],
        "human"
    );
    let signed_digest =
        ledger_signed["ledger"]["gates"]["irreversibility_sign_off"]["target_digest"]
            .as_str()
            .context("expected target_digest")?
            .to_owned();

    // Build starts, completes, reviews, verifies, and finalizes cleanly — build commits keep sign-off current.
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "b1")
        .args(["todo", "stamp", "drop-legacy", "--build-started"])
        .assert()
        .success();
    complete_build_review_and_verify(
        &tracked,
        "drop-legacy",
        &worktree,
        "lead",
        "b1",
        "r1",
        "// v1 migration\n",
    )?;
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "lead")
        .args(["todo", "stamp", "drop-legacy", "--finalize-ready"])
        .assert()
        .success();

    // Revising preparation (even reverting content back to v1) invalidates sign-off and blocks both build and finalize.
    tracked.todo([
        "artifacts",
        "write",
        "drop-legacy",
        "implementation-plan",
        "Plan v2: also drop audit archive.",
    ]);
    tracked.todo([
        "artifacts",
        "write",
        "drop-legacy",
        "implementation-plan",
        "Plan v1: drop legacy billing table.",
    ]);
    tracked.todo([
        "artifacts",
        "write",
        "drop-legacy",
        "plan-review-findings",
        "Re-approved plan.",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .env("T3CODE_THREAD_ID", "plan-reviewer-2")
        .args([
            "todo",
            "stamp",
            "drop-legacy",
            "--verdict",
            "approve",
            "--phase",
            "plan_review",
        ])
        .assert()
        .success();

    let ledger_stale = show_json(&tracked, "drop-legacy")?;
    assert_eq!(
        ledger_stale["ledger"]["gates"]["irreversibility_sign_off"]["status"],
        "pending"
    );
    assert_eq!(
        ledger_stale["ledger"]["gates"]["irreversibility_sign_off"]["target_digest"],
        signed_digest
    );

    // Carrying an earlier irreversibility sign-off is always refused.
    let db = Connection::open(tracked.env.instrukt_home().join("state/instrukt.db"))?;
    let sign_off_seq: u64 = db.query_row(
        "SELECT sequence FROM stamps WHERE fact = 'approval' ORDER BY sequence DESC LIMIT 1",
        [],
        |r| r.get(0),
    )?;
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args([
            "todo",
            "stamp",
            "drop-legacy",
            "--irreversible-sign-off",
            "--carry-from",
            &sign_off_seq.to_string(),
        ])
        .assert()
        .failure();

    // Both build start and finalize-ready are refused until a fresh human sign-off is recorded.
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "b1")
        .args(["todo", "stamp", "drop-legacy", "--build-started"])
        .assert()
        .failure();
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "lead")
        .args(["todo", "stamp", "drop-legacy", "--finalize-ready"])
        .assert()
        .failure();

    // Fresh human sign-off restores eligibility.
    tracked.todo([
        "stamp",
        "drop-legacy",
        "--irreversible-sign-off",
        "--by",
        "human",
        "--session",
        "thread-host:thread-10",
    ]);
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "lead")
        .args(["todo", "stamp", "drop-legacy", "--finalize-ready"])
        .assert()
        .success();
    Ok(())
}

// spec: project/instrukt/spec/feature/workflow/irreversible-work-sign-off UC-IS2
#[test]
fn irreversible_work_proceeds_autonomously_when_sign_off_setting_is_off() -> Result<()> {
    let tracked = Tracked::without_nats(false);

    prepare_change(&tracked, "send-notice", "Plan: broadcast external webhook.");
    tracked.todo([
        "stamp",
        "send-notice",
        "--irreversible",
        "true",
        "--reason",
        "sends external webhook notifications",
    ]);

    let ledger = show_json(&tracked, "send-notice")?;
    assert_eq!(ledger["ledger"]["irreversibility"]["irreversible"], true);
    assert_eq!(
        ledger["ledger"]["gates"]["irreversibility_sign_off"]["status"],
        "not_required"
    );

    tracked.tick();
    let issue_num = first_issue_number(&tracked)?;
    assert!(!issue_labels(&tracked, issue_num)?.contains(&"needs-sign-off".to_owned()));
    assert!(!marked_needs_you(&tracked, issue_num)?);

    let worktree = setup_build_workspace(&tracked, "send-notice", "lead", "b1")?;
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "b1")
        .args(["todo", "stamp", "send-notice", "--build-started"])
        .assert()
        .success();
    complete_build_review_and_verify(
        &tracked,
        "send-notice",
        &worktree,
        "lead",
        "b1",
        "r1",
        "// webhook call\n",
    )?;
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "lead")
        .args(["todo", "stamp", "send-notice", "--finalize-ready"])
        .assert()
        .success();
    Ok(())
}

#[test]
fn late_post_build_classification_blocks_handoff_until_human_sign_off() -> Result<()> {
    let tracked = Tracked::without_nats(false);
    enable_project_sign_off(&tracked);

    prepare_change(&tracked, "late-flag", "Plan: update billing schema.");
    let worktree = setup_build_workspace(&tracked, "late-flag", "lead", "b1")?;
    // Unclassified at build start: build proceeds.
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "b1")
        .args(["todo", "stamp", "late-flag", "--build-started"])
        .assert()
        .success();
    complete_build_review_and_verify(
        &tracked,
        "late-flag",
        &worktree,
        "lead",
        "b1",
        "r1",
        "// irreversible migration\n",
    )?;

    // Late irreversibility classification during review blocks finalization.
    tracked.todo([
        "stamp",
        "late-flag",
        "--irreversible",
        "true",
        "--reason",
        "irreversible migration discovered in review",
    ]);
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "lead")
        .args(["todo", "stamp", "late-flag", "--finalize-ready"])
        .assert()
        .failure();

    // Reflection surfaces needs-sign-off and Needs you: Yes on GitHub.
    tracked.tick();
    let issue_num = first_issue_number(&tracked)?;
    assert!(issue_labels(&tracked, issue_num)?.contains(&"needs-sign-off".to_owned()));
    assert!(marked_needs_you(&tracked, issue_num)?);

    // Human sign-off unblocks finalize-ready and clears needs-sign-off and Needs you.
    tracked.todo([
        "stamp",
        "late-flag",
        "--irreversible-sign-off",
        "--by",
        "human",
        "--session",
        "thread-host:thread-12",
    ]);
    tracked
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", "lead")
        .args(["todo", "stamp", "late-flag", "--finalize-ready"])
        .assert()
        .success();
    tracked.tick();
    assert!(!issue_labels(&tracked, issue_num)?.contains(&"needs-sign-off".to_owned()));
    assert!(!marked_needs_you(&tracked, issue_num)?);
    Ok(())
}

#[test]
fn project_override_isolates_irreversible_sign_off_and_unclassified_work_proceeds() -> Result<()> {
    let tracked = Tracked::without_nats(false);
    enable_project_sign_off(&tracked);

    // Second project in the same isolated home omits `workflow.irreversible_sign_off` (inherits false)
    // and reuses the `acme` workflow domain already published by `demo`.
    let beta = tracked.env.git_repo("beta");
    tracked.github.add_repo("acme/beta");
    beta.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: beta\nmodules: {{todos: true}}\n\
             runner: {{autostart: {{enabled: false}}}}\nworkflow: {{domain: acme}}\n\
             github: {{repository: acme/beta}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    beta.commit("config: beta project");
    documented::sync(&tracked.env, &beta);
    if !beta.git(["status", "--porcelain"]).is_empty() {
        beta.commit("fixture: published");
    }

    // Project A (enabled): classified todo is blocked at build start.
    prepare_change(&tracked, "alpha-irr", "Plan for alpha irreversible.");
    tracked.todo([
        "stamp",
        "alpha-irr",
        "--irreversible",
        "true",
        "--reason",
        "deletes old data",
    ]);
    let alpha_irr_wt = setup_build_workspace(&tracked, "alpha-irr", "lead-a1", "b-a1")?;
    tracked
        .env
        .instrukt(&alpha_irr_wt)
        .env("T3CODE_THREAD_ID", "b-a1")
        .args(["todo", "stamp", "alpha-irr", "--build-started"])
        .assert()
        .failure();

    // Project A (enabled): unclassified todo proceeds at build start.
    prepare_change(&tracked, "alpha-normal", "Plan for normal change.");
    let alpha_norm_wt = setup_build_workspace(&tracked, "alpha-normal", "lead-a2", "b-a2")?;
    tracked
        .env
        .instrukt(&alpha_norm_wt)
        .env("T3CODE_THREAD_ID", "b-a2")
        .args(["todo", "stamp", "alpha-normal", "--build-started"])
        .assert()
        .success();

    // Project B (inherits home false): classified todo proceeds at build start without sign-off.
    let beta_todo = |args: &[&str]| {
        tracked
            .env
            .instrukt(beta.path())
            .arg("todo")
            .args(args)
            .assert()
            .success();
    };
    beta_todo(&[
        "create",
        "beta-irr",
        "Drop beta table.",
        "--kind",
        "change",
        "--approved",
    ]);
    beta_todo(&[
        "artifacts",
        "write",
        "beta-irr",
        "implementation-plan",
        "Plan for beta irreversible.",
    ]);
    beta_todo(&[
        "artifacts",
        "write",
        "beta-irr",
        "plan-review-findings",
        "Approved.",
    ]);
    tracked
        .env
        .instrukt(beta.path())
        .env("T3CODE_THREAD_ID", "beta-reviewer")
        .args([
            "todo",
            "stamp",
            "beta-irr",
            "--verdict",
            "approve",
            "--phase",
            "plan_review",
        ])
        .assert()
        .success();
    beta_todo(&[
        "stamp",
        "beta-irr",
        "--irreversible",
        "true",
        "--reason",
        "drops beta table",
    ]);
    tracked
        .env
        .instrukt(beta.path())
        .args(["todo", "stamp", "beta-irr", "--build-started"])
        .assert()
        .success();
    Ok(())
}

#[test]
fn fast_track_bug_enters_build_entry_wait_and_sign_off_transitions_to_work_gate_hold() -> Result<()>
{
    let tracked = Tracked::without_nats(true);
    let cfg = tracked.repo.read("instrukt.yaml");
    tracked.repo.write(
        "instrukt.yaml",
        &cfg.replace(
            "runner: {autostart: {enabled: true}}",
            "runner: {autostart: {enabled: true, work: {bug: false}}}",
        )
        .replace(
            "workflow: {domain: acme}",
            "workflow: {domain: acme, irreversible_sign_off: true}",
        ),
    );

    // File a fast-track bug (no implementation-plan) and classify it irreversible.
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args([
            "bugs",
            "report",
            "--approved",
            "Repair corrupted ledger",
            "--project",
            "demo",
            "--body",
            "Corrupted rows require destructive repair.",
        ])
        .assert()
        .success();
    let slug = "fix-repair-corrupted-ledger";
    tracked.todo([
        "stamp",
        slug,
        "--irreversible",
        "true",
        "--reason",
        "destructive database repair",
    ]);

    // Build start on plan-less fast-track bug is refused AND records IrreversibilityWait.
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", slug, "--build-started"])
        .assert()
        .failure();
    let db = Connection::open(tracked.env.instrukt_home().join("state/instrukt.db"))?;
    let wait_count: i64 = db.query_row(
        "SELECT count(*) FROM stamps WHERE fact = 'irreversibility_wait'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(wait_count, 1);

    // Tick reflects needs-sign-off and Needs you: Yes without dispatching build.
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);
    let issue_num = first_issue_number(&tracked)?;
    let labels_waiting = issue_labels(&tracked, issue_num)?;
    assert!(labels_waiting.contains(&"needs-sign-off".to_owned()));
    assert!(!labels_waiting.contains(&"on-hold".to_owned()));
    assert!(marked_needs_you(&tracked, issue_num)?);

    // Owner removes needs-sign-off on GitHub -> sign-off commits AND automatic build-entry hold
    // (`on-hold` + `work_gate_held`) is placed because `runner.autostart.work.bug` is false.
    tracked
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "admin");
    tracked.github.edit_issue(REPOSITORY, issue_num, |issue| {
        issue.labels.retain(|l| l != "needs-sign-off");
    });
    tracked.github.seed_event(
        REPOSITORY,
        issue_num,
        serde_json::json!({
            "event": "unlabeled",
            "label": {"name": "needs-sign-off"},
            "actor": {"login": "alice", "id": 100, "node_id": "U_100", "type": "User"},
            "created_at": "2026-11-06T12:00:00Z"
        }),
    );

    tracked.tick();
    assert_eq!(
        tracked.rt.started_count(),
        0,
        "automatic build-entry hold must keep bug held after sign-off"
    );
    let labels_held = issue_labels(&tracked, issue_num)?;
    assert!(!labels_held.contains(&"needs-sign-off".to_owned()));
    assert!(labels_held.contains(&"on-hold".to_owned()));
    assert!(marked_needs_you(&tracked, issue_num)?);

    let held_stamps: i64 = db.query_row(
        "SELECT count(*) FROM stamps WHERE fact = 'work_gate_held'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(held_stamps, 1);
    Ok(())
}
