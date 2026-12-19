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
        .issues(REPOSITORY)?
        .first()
        .and_then(|issue| issue["number"].as_u64())
        .context("expected reflected issue number")
}

fn issue_labels(tracked: &Tracked, number: u64) -> Result<Vec<String>> {
    let issue = tracked
        .github
        .issue(REPOSITORY, number)?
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
        .issue(REPOSITORY, number)?
        .context("expected reflected issue")?;
    issue["body"]
        .as_str()
        .map(str::to_owned)
        .context("expected issue body")
}

fn board_fields_text(tracked: &Tracked, number: u64) -> Result<String> {
    let issue = tracked
        .github
        .issue(REPOSITORY, number)?
        .context("expected reflected issue")?;
    let node = issue["node_id"]
        .as_str()
        .context("expected issue node_id")?;
    let mut fields = tracked
        .github
        .project_items("acme", 1)?
        .into_iter()
        .find(|(n, _)| n == node)
        .context("expected board item for reflected issue")?
        .1;
    fields.sort();
    Ok(fields
        .into_iter()
        .map(|(k, v)| format!("{k} = {v}"))
        .collect::<Vec<_>>()
        .join(", "))
}

fn github_labels_and_board_text(tracked: &Tracked, number: u64) -> Result<String> {
    Ok(format!(
        "labels: {}\nboard: {}",
        sorted_issue_labels_text(tracked, number)?,
        board_fields_text(tracked, number)?
    ))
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
    // Attempting build start enters native IrreversibilityWait and refuses without sign-off.
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "drop-legacy", "--build-started"])
        .assert()
        .failure();

    // Runner tick reflects the waiting state without dispatching build.
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);

    let ledger_before = show_json(&tracked, "drop-legacy")?;
    assert_eq!(
        ledger_before["ledger"]["irreversibility"]["irreversible"],
        true
    );
    insta::assert_snapshot!(
        crate::fixtures::work::redact(&tracked.todo(["show", "drop-legacy"])),
        @"
    drop-legacy · change · active
    identity: <id 1>
    record status: active
    created: <time> by Test Developer
    revision: 6
    intent:
      Drop deprecated billing columns.
    reflection: reflected to GitHub
    issue: #1
    claim: not held
    hold: none
    artifacts:
      input (1 version)
        <digest 1> by Test Developer at <time>
      implementation-plan (1 version)
        <digest 2> by Test Developer at <time>
      plan-review-findings (1 version)
        <digest 3> by Test Developer at <time>
    stamps:
      #4 <time> plan_review verdict approve — target <digest 2>, report <digest 3> — by session t3:plan-reviewer, model unknown, eval <digest 4>
      #5 <time> irreversible: true — drops legacy billing table permanently — by Test Developer, eval <digest 4>
      #6 <time> irreversibility wait — preparation <digest 5> — by Test Developer, eval <digest 4>
    irreversible: true (drops legacy billing table permanently; by Test Developer #5)
    irreversibility sign-off: pending human approval (<digest 5>)
    "
    );

    let issue_num = first_issue_number(&tracked)?;
    insta::assert_snapshot!(
        format!(
            "{}\n{}",
            github_labels_and_board_text(&tracked, issue_num)?,
            crate::fixtures::work::redact(&issue_body(&tracked, issue_num)?)
        ),
        @"
    labels: instrukt, kind:change, needs-sign-off, status:active
    board: Needs you = Yes, Record status = active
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
    let signed_digest =
        ledger_signed["ledger"]["gates"]["irreversibility_sign_off"]["target_digest"].clone();
    insta::assert_snapshot!(
        crate::fixtures::work::redact(&tracked.todo(["show", "drop-legacy"])),
        @"
    drop-legacy · change · active
    identity: <id 1>
    record status: active
    created: <time> by Test Developer
    revision: 11
    intent:
      Drop deprecated billing columns.
    reflection: pending: not yet reflected
    issue: #1
    claim: held since <time> by session t3:lead
    hold: none
    sessions:
      todo-owner/1: t3:lead
        key: instrukt:todo:demo/<id 1>:todo-owner:1
        branch: drop-legacy/work; base: <commit 1>
        worktree: [TMP]/native-drop-legacy
      builder/1: t3:b1
        key: instrukt:todo:demo/<id 1>:builder:1
        branch: drop-legacy/work; base: <commit 1>
        worktree: [TMP]/native-drop-legacy
    artifacts:
      input (1 version)
        <digest 1> by Test Developer at <time>
      implementation-plan (1 version)
        <digest 2> by Test Developer at <time>
      plan-review-findings (1 version)
        <digest 3> by Test Developer at <time>
    stamps:
      #4 <time> plan_review verdict approve — target <digest 2>, report <digest 3> — by session t3:plan-reviewer, model unknown, eval <digest 4>
      #5 <time> irreversible: true — drops legacy billing table permanently — by Test Developer, eval <digest 4>
      #6 <time> irreversibility wait — preparation <digest 5> — by Test Developer, eval <digest 4>
      #7 <time> irreversibility approved by a human — <digest 5> — by session thread-host:thread-9, model unknown, eval <digest 4>
    workspace:
      branch: drop-legacy/work
      worktree: [TMP]/native-drop-legacy (clean)
      head: <commit 1>
    irreversible: true (drops legacy billing table permanently; by Test Developer #5)
    irreversibility sign-off: approved by human (<digest 5>)
    "
    );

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
        ledger_stale["ledger"]["gates"]["irreversibility_sign_off"]["target_digest"],
        signed_digest
    );
    insta::assert_snapshot!(
        crate::fixtures::work::redact(&tracked.todo(["show", "drop-legacy"])),
        @"
    drop-legacy · change · active
    identity: <id 1>
    record status: active
    created: <time> by Test Developer
    revision: 24
    intent:
      Drop deprecated billing columns.
    reflection: pending: not yet reflected
    issue: #1
    claim: held since <time> by session t3:lead
    hold: none
    sessions:
      todo-owner/1: t3:lead
        key: instrukt:todo:demo/<id 1>:todo-owner:1
        branch: drop-legacy/work; base: <commit 1>
        worktree: [TMP]/native-drop-legacy
      builder/1: t3:b1
        key: instrukt:todo:demo/<id 1>:builder:1
        branch: drop-legacy/work; base: <commit 1>
        worktree: [TMP]/native-drop-legacy
        completion: stamp #9; head: <commit 2>
        released: <time>
      build-reviewer/1: t3:r1
        key: instrukt:todo:demo/<id 1>:build-reviewer:1
        branch: drop-legacy/work; base: <commit 2>
        worktree: [TMP]/native-drop-legacy
        completion: stamp #11; head: <commit 2>
        released: <time>
    artifacts:
      input (1 version)
        <digest 1> by Test Developer at <time>
      implementation-plan (3 versions)
        <digest 2> by Test Developer at <time>
        <digest 3> by Test Developer at <time>
        <digest 2> by Test Developer at <time>
      plan-review-findings (2 versions)
        <digest 4> by Test Developer at <time>
        <digest 5> by Test Developer at <time>
      review-findings (1 version)
        <digest 6> by Test Developer at <time>
      verification-findings (1 version)
        <digest 7> by Test Developer at <time>
    stamps:
      #4 <time> plan_review verdict approve — target <digest 2>, report <digest 4> — by session t3:plan-reviewer, model unknown, eval <digest 8>
      #5 <time> irreversible: true — drops legacy billing table permanently — by Test Developer, eval <digest 8>
      #6 <time> irreversibility wait — preparation <digest 9> — by Test Developer, eval <digest 8>
      #7 <time> irreversibility approved by a human — <digest 9> — by session thread-host:thread-9, model unknown, eval <digest 8>
      #8 <time> build started — base <commit 1>, plan <digest 2> — by session t3:b1 as builder, model codex gpt-test, eval <digest 8>
      #9 <time> build complete — head <commit 2> — by session t3:b1 as builder, model codex gpt-test, eval <digest 8>
      #11 <time> build_review verdict approve — commit <commit 2>, report <digest 6> — by session t3:r1 as build-reviewer, model codex gpt-test, eval <digest 8>
      #13 <time> verification tier_0_skip — commit <commit 2>, report <digest 7> — by session t3:lead as todo-owner, model unknown, eval <digest 8>
      #14 <time> finalize ready — commit <commit 2> — by session t3:lead as todo-owner, model unknown, eval <digest 8>
      #18 <time> plan_review verdict approve — target <digest 2>, report <digest 5> — by session t3:plan-reviewer-2, model unknown, eval <digest 8>
    workspace:
      branch: drop-legacy/work
      worktree: [TMP]/native-drop-legacy (clean)
      head: <commit 2>
      remote: <commit 2> (in sync)
    irreversible: true (drops legacy billing table permanently; by Test Developer #5)
    irreversibility sign-off: pending human approval (<digest 9>)
    "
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
    insta::assert_snapshot!(
        crate::fixtures::work::redact(&tracked.todo(["show", "send-notice"])),
        @"
    send-notice · change · active
    identity: <id 1>
    record status: active
    created: <time> by Test Developer
    revision: 5
    intent:
      Drop deprecated billing columns.
    reflection: pending: not yet reflected
    claim: not held
    hold: none
    artifacts:
      input (1 version)
        <digest 1> by Test Developer at <time>
      implementation-plan (1 version)
        <digest 2> by Test Developer at <time>
      plan-review-findings (1 version)
        <digest 3> by Test Developer at <time>
    stamps:
      #4 <time> plan_review verdict approve — target <digest 2>, report <digest 3> — by session t3:plan-reviewer, model unknown, eval <digest 4>
      #5 <time> irreversible: true — sends external webhook notifications — by Test Developer, eval <digest 4>
    irreversible: true (sends external webhook notifications; by Test Developer #5)
    "
    );

    tracked.tick();
    let issue_num = first_issue_number(&tracked)?;
    insta::assert_snapshot!(
        github_labels_and_board_text(&tracked, issue_num)?,
        @"
    labels: instrukt, kind:change, status:active
    board: Record status = active
    "
    );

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
    insta::assert_snapshot!(
        github_labels_and_board_text(&tracked, issue_num)?,
        @"
    labels: instrukt, kind:change, needs-sign-off, status:active
    board: Needs you = Yes, Record status = active
    "
    );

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
    insta::assert_snapshot!(
        github_labels_and_board_text(&tracked, issue_num)?,
        @"
    labels: instrukt, kind:change, status:active
    board: Record status = active
    "
    );
    Ok(())
}

#[test]
fn project_override_isolates_irreversible_sign_off_and_unclassified_work_proceeds() -> Result<()> {
    let tracked = Tracked::without_nats(false);
    enable_project_sign_off(&tracked);

    // Second project in the same isolated home omits `workflow.irreversible_sign_off` (inherits false)
    // and reuses the `acme` workflow domain already published by `demo`.
    let beta = tracked.env.git_repo("beta");
    tracked.github.add_repo("acme/beta").unwrap();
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
    tracked.repo.commit("config: enable irreversible sign-off");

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

    // Build start on plan-less fast-track bug is refused AND records IrreversibilityWait idempotently.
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
    let rev_after_first = show_json(&tracked, slug)?["record"]["revision"]
        .as_u64()
        .context("expected revision")?;

    // Second refused build start must not duplicate IrreversibilityWait or advance revision.
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", slug, "--build-started"])
        .assert()
        .failure();
    let wait_count_2: i64 = db.query_row(
        "SELECT count(*) FROM stamps WHERE fact = 'irreversibility_wait'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(wait_count_2, 1);
    assert_eq!(
        show_json(&tracked, slug)?["record"]["revision"].as_u64(),
        Some(rev_after_first)
    );

    // Held plan-less fast-track bug refuses on hold without writing IrreversibilityWait or advancing revision.
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args([
            "bugs",
            "report",
            "--approved",
            "Held destructive repair",
            "--project",
            "demo",
            "--body",
            "Held bug.",
        ])
        .assert()
        .success();
    let held_slug = "fix-held-destructive-repair";
    tracked.todo([
        "update",
        held_slug,
        "--hold",
        "--reason",
        "manual hold",
        "--needs-human",
        "true",
    ]);
    tracked.todo([
        "stamp",
        held_slug,
        "--irreversible",
        "true",
        "--reason",
        "destructive database repair",
    ]);
    let held_rev_before = show_json(&tracked, held_slug)?["record"]["revision"]
        .as_u64()
        .context("expected held revision")?;
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", held_slug, "--build-started"])
        .assert()
        .failure();
    assert_eq!(
        show_json(&tracked, held_slug)?["record"]["revision"].as_u64(),
        Some(held_rev_before)
    );
    let held_wait_count: i64 = db.query_row(
        "SELECT count(*) FROM stamps WHERE fact = 'irreversibility_wait'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(held_wait_count, 1);

    // Tick reflects needs-sign-off and Needs you: Yes without dispatching build.
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);
    let issue_num = tracked
        .github
        .issues(REPOSITORY)
        .unwrap()
        .into_iter()
        .find(|issue| issue["title"].as_str() == Some(slug))
        .and_then(|issue| issue["number"].as_u64())
        .context("expected issue for unheld fast-track bug")?;
    insta::assert_snapshot!(
        github_labels_and_board_text(&tracked, issue_num)?,
        @"
    labels: instrukt, kind:bug, needs-sign-off, status:active
    board: Needs you = Yes, Record status = active
    "
    );

    // Owner removes needs-sign-off on GitHub -> sign-off commits AND automatic build-entry hold
    // (`on-hold` + `work_gate_held`) is placed because `runner.autostart.work.bug` is false.
    tracked
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "admin")
        .unwrap();
    tracked
        .github
        .edit_issue(REPOSITORY, issue_num, |issue| {
            issue.labels.retain(|l| l != "needs-sign-off");
        })
        .unwrap();
    tracked
        .github
        .seed_event(
            REPOSITORY,
            issue_num,
            serde_json::json!({
                "event": "unlabeled",
                "label": {"name": "needs-sign-off"},
                "actor": {"login": "alice", "id": 100, "node_id": "U_100", "type": "User"},
                "created_at": "2026-11-06T12:00:00Z"
            }),
        )
        .unwrap();

    tracked.tick_sweep();
    assert_eq!(
        tracked.rt.started_count(),
        0,
        "automatic build-entry hold must keep bug held after sign-off"
    );
    insta::assert_snapshot!(
        github_labels_and_board_text(&tracked, issue_num)?,
        @"
    labels: instrukt, kind:bug, on-hold, status:active
    board: Needs you = Yes, Record status = held
    "
    );

    let held_stamps: i64 = db.query_row(
        "SELECT count(*) FROM stamps WHERE fact = 'work_gate_held'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(held_stamps, 1);
    Ok(())
}

#[test]
fn build_entry_irreversibility_wait_defers_work_gate_hold_until_sign_off_or_reclassification()
-> Result<()> {
    let tracked = Tracked::without_nats(true);
    let cfg = tracked.repo.read("instrukt.yaml");
    tracked.repo.write(
        "instrukt.yaml",
        &cfg.replace(
            "runner: {autostart: {enabled: true}}",
            "runner: {autostart: {enabled: true, prep: {enabled: true}, work: {enabled: false}}}",
        )
        .replace(
            "workflow: {domain: acme}",
            "workflow: {domain: acme, irreversible_sign_off: true}",
        ),
    );
    tracked
        .repo
        .commit("config: gate work autostart and irreversible sign-off");

    let setup_waiting_at_build_entry = |slug: &str| {
        tracked.todo([
            "create",
            slug,
            "Planned change.",
            "--kind",
            "change",
            "--approved",
        ]);
        tracked.todo(["artifacts", "write", slug, "implementation-plan", "Plan v1"]);
        tracked.todo([
            "stamp",
            slug,
            "--irreversible",
            "true",
            "--reason",
            "drops table",
        ]);
        tracked
            .env
            .instrukt(tracked.repo.path())
            .args(["todo", "stamp", slug, "--build-started"])
            .assert()
            .failure();
    };

    let db = Connection::open(tracked.env.instrukt_home().join("state/instrukt.db"))?;
    let work_gate_held_for = |slug: &str| -> Result<i64> {
        Ok(db.query_row(
            "SELECT count(*) FROM stamps s JOIN todos t ON t.id = s.todo_id WHERE t.slug = ?1 AND s.fact = 'work_gate_held'",
            [slug],
            |r| r.get(0),
        )?)
    };

    // 1. Local sign-off transitions from IrreversibilityWait directly into automatic hold.
    setup_waiting_at_build_entry("signed-gate");
    assert!(show_json(&tracked, "signed-gate")?["ledger"]["hold_reason"].is_null());
    assert_eq!(work_gate_held_for("signed-gate")?, 0);

    tracked.todo([
        "stamp",
        "signed-gate",
        "--irreversible-sign-off",
        "--by",
        "human",
        "--session",
        "thread-host:thread-21",
    ]);
    assert!(!show_json(&tracked, "signed-gate")?["ledger"]["hold_reason"].is_null());
    assert_eq!(work_gate_held_for("signed-gate")?, 1);

    // 2. Reclassifying --irreversible false also places WorkGateHeld + automatic hold atomically.
    setup_waiting_at_build_entry("cleared-gate");
    assert!(show_json(&tracked, "cleared-gate")?["ledger"]["hold_reason"].is_null());
    assert_eq!(work_gate_held_for("cleared-gate")?, 0);

    tracked.todo([
        "stamp",
        "cleared-gate",
        "--irreversible",
        "false",
        "--reason",
        "kept dual-write backwards-compatible",
    ]);
    assert!(!show_json(&tracked, "cleared-gate")?["ledger"]["hold_reason"].is_null());
    assert_eq!(work_gate_held_for("cleared-gate")?, 1);
    Ok(())
}

fn sorted_issue_labels_text(tracked: &Tracked, number: u64) -> Result<String> {
    let mut labels = issue_labels(tracked, number)?;
    labels.sort();
    Ok(labels.join(", "))
}

#[test]
fn deferred_inbound_verification_defers_artifact_uploads_and_preserves_remote_bidirectional_labels()
-> Result<()> {
    use crate::common::github::CannedResponse;

    let tracked = Tracked::without_nats(false);
    enable_project_sign_off(&tracked);

    prepare_change(&tracked, "defer-upload", "Plan v1.");
    tracked.todo([
        "stamp",
        "defer-upload",
        "--irreversible",
        "true",
        "--reason",
        "drops legacy index",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "defer-upload", "--build-started"])
        .assert()
        .failure();

    // First tick creates issue, uploads plan v1, and sets needs-sign-off + sign_off_reflected = 1.
    tracked.tick();
    let issue_num = first_issue_number(&tracked)?;
    insta::assert_snapshot!(
        sorted_issue_labels_text(&tracked, issue_num)?,
        @"instrukt, kind:change, needs-sign-off, status:active"
    );
    let plan_versions = || -> usize {
        tracked
            .github
            .artifacts(REPOSITORY, issue_num)
            .unwrap()
            .into_iter()
            .find(|a| {
                a["artifact"]["name"].as_str()
                    == Some(instrukt_todos::evidence::artifact_names::IMPLEMENTATION_PLAN)
            })
            .and_then(|a| a["versions"].as_array().map(Vec::len))
            .unwrap_or(0)
    };
    assert_eq!(plan_versions(), 1);

    // Write plan v2 locally (pending reflection with unuploaded artifact version),
    // while remote issue has on-hold added and needs-sign-off removed by alice whose permission
    // lookup fails transiently on this tick.
    tracked.todo([
        "artifacts",
        "write",
        "defer-upload",
        "implementation-plan",
        "Plan v2: adds extra drop.",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "defer-upload", "--build-started"])
        .assert()
        .failure();

    tracked
        .github
        .edit_issue(REPOSITORY, issue_num, |issue| {
            issue.labels.retain(|l| l != "needs-sign-off");
            issue.labels.push("on-hold".to_owned());
        })
        .unwrap();
    let event_id = tracked
        .github
        .seed_event(
            REPOSITORY,
            issue_num,
            serde_json::json!({
                "event": "unlabeled",
                "label": {"name": "needs-sign-off"},
                "actor": {"login": "alice", "id": 301, "node_id": "U_301", "type": "User"},
                "created_at": "2026-11-06T13:00:00Z"
            }),
        )
        .unwrap();
    tracked
        .github
        .respond_once(
            "GET",
            "/collaborators/alice/permission",
            CannedResponse {
                status: 500,
                headers: vec![],
                body: serde_json::json!({"message": "transient error"}),
            },
        )
        .unwrap();

    // During deferred sweep: artifact upload is skipped, both remote bidirectional labels are
    // preserved, pending remains 1, and sign_off_reflected stays 1.
    tracked.tick_sweep();
    assert_eq!(
        plan_versions(),
        1,
        "plan v2 upload must remain deferred while bidirectional label verification is outstanding"
    );
    insta::assert_snapshot!(
        sorted_issue_labels_text(&tracked, issue_num)?,
        @"instrukt, kind:change, on-hold, status:active"
    );

    let db = Connection::open(tracked.env.instrukt_home().join("state/instrukt.db"))?;
    let (pending, sign_off_reflected): (i64, i64) = db.query_row(
        "SELECT pending, sign_off_reflected FROM reflections WHERE issue_number = ?1",
        [issue_num],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(pending, 1);
    assert_eq!(sign_off_reflected, 1);

    // Next sweep: alice resolves as admin, but plan v2 was NOT yet reflected when alice clicked,
    // so the action is recorded without an approval stamp, flush uploads plan v2, and needs-sign-off is restored.
    tracked
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "admin")
        .unwrap();
    tracked.tick_sweep();

    let recorded_actions: i64 = db.query_row(
        "SELECT count(*) FROM github_label_actions WHERE issue_number = ?1 AND action_id = ?2",
        [issue_num, event_id],
        |r| r.get(0),
    )?;
    assert_eq!(recorded_actions, 1);
    let approval_stamps: i64 = db.query_row(
        "SELECT count(*) FROM stamps WHERE fact = 'approval'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(approval_stamps, 0);
    assert_eq!(plan_versions(), 2);
    insta::assert_snapshot!(
        sorted_issue_labels_text(&tracked, issue_num)?,
        @"instrukt, kind:change, needs-sign-off, status:active"
    );
    Ok(())
}

#[test]
fn mid_flight_sign_off_toggle_reflects_without_board_or_while_held_and_goes_quiet() -> Result<()> {
    let tracked = Tracked::without_nats(false);
    // Remove board declaration so board reflection is absent (`board.is_none()`).
    let cfg = tracked.repo.read("instrukt.yaml");
    tracked
        .repo
        .write("instrukt.yaml", &cfg.replace("board: acme/1\n", ""));
    tracked.repo.commit("config: remove board declaration");

    prepare_change(&tracked, "toggle-held", "Plan: irreversible toggle test.");
    tracked.todo(["stamp", "toggle-held", "--build-started"]);
    tracked.todo([
        "update",
        "toggle-held",
        "--hold",
        "--reason",
        "manual hold",
        "--needs-human",
        "true",
    ]);
    tracked.todo([
        "stamp",
        "toggle-held",
        "--irreversible",
        "true",
        "--reason",
        "drops archive table",
    ]);

    // First tick with setting off: issue reflects on-hold without needs-sign-off; sign_off_reflected = 0.
    tracked.tick();
    let issue_num = first_issue_number(&tracked)?;
    insta::assert_snapshot!(
        sorted_issue_labels_text(&tracked, issue_num)?,
        @"instrukt, kind:change, on-hold, status:active"
    );

    let db = Connection::open(tracked.env.instrukt_home().join("state/instrukt.db"))?;
    let reflected_before: i64 = db.query_row(
        "SELECT sign_off_reflected FROM reflections WHERE issue_number = ?1",
        [issue_num],
        |r| r.get(0),
    )?;
    assert_eq!(reflected_before, 0);

    // Toggle workflow.irreversible_sign_off: true mid-flight without mutating the todo record.
    let updated_cfg = tracked.repo.read("instrukt.yaml");
    tracked.repo.write(
        "instrukt.yaml",
        &updated_cfg.replace(
            "workflow: {domain: acme}",
            "workflow: {domain: acme, irreversible_sign_off: true}",
        ),
    );
    tracked.repo.commit("config: enable irreversible sign-off");

    tracked.tick();
    insta::assert_snapshot!(
        format!(
            "labels: {}\n{}",
            sorted_issue_labels_text(&tracked, issue_num)?,
            crate::fixtures::work::redact(&issue_body(&tracked, issue_num)?)
        ),
        @"
    labels: instrukt, kind:change, needs-sign-off, on-hold, status:active
    <!-- instrukt:todo:<id 1> -->
    **Kind:** change · **Status:** held
    **On hold:** manual hold
    **Awaiting approval:** irreversibility `217661751f5e`

    ## Intent

    Drop deprecated billing columns.
    "
    );
    let reflected_after: i64 = db.query_row(
        "SELECT sign_off_reflected FROM reflections WHERE issue_number = ?1",
        [issue_num],
        |r| r.get(0),
    )?;
    assert_eq!(reflected_after, 1);

    // Subsequent tick with no further changes issues zero PATCH requests to the issue.
    tracked.github.clear_requests().unwrap();
    tracked.tick();
    let patches = tracked
        .github
        .requests_to("PATCH", &format!("/repos/{REPOSITORY}/issues/{issue_num}"))
        .unwrap();
    assert!(
        patches.is_empty(),
        "steady-state tick after mid-flight sync must issue zero issue PATCH calls: {patches:?}"
    );
    Ok(())
}

#[test]
fn continuing_owner_plan_free_build_entry_and_native_sign_off_dispatch_without_plan_review()
-> Result<()> {
    let tracked = Tracked::without_nats(true);
    let cfg = tracked.repo.read("instrukt.yaml");
    tracked.repo.write(
        "instrukt.yaml",
        &cfg.replace(
            "runner: {autostart: {enabled: true}}",
            "runner: {autostart: {enabled: true, prep: {enabled: false}, work: {enabled: true}}}",
        )
        .replace(
            "workflow: {domain: acme}",
            "workflow: {domain: acme, irreversible_sign_off: true}",
        ),
    );
    tracked
        .repo
        .commit("config: prep off, work on, irreversible sign-off on");

    // 1. Reversible plan-free change crosses --build-started directly without implementation-plan.
    tracked.todo([
        "create",
        "plan-free-rev",
        "Small reversible runtime alignment.",
        "--kind",
        "change",
        "--approved",
    ]);
    tracked.todo([
        "stamp",
        "plan-free-rev",
        "--irreversible",
        "false",
        "--reason",
        "reversible change",
    ]);
    let build_out = crate::common::stdout(
        &tracked
            .env
            .instrukt(tracked.repo.path())
            .args(["todo", "stamp", "plan-free-rev", "--build-started"])
            .assert()
            .success(),
    );
    assert!(
        build_out.contains("build started — base ") && !build_out.contains(", plan "),
        "plan-free build-started output should omit plan digest: {build_out}"
    );
    let show_rev = crate::common::stdout(
        &tracked
            .env
            .instrukt(tracked.repo.path())
            .args(["todo", "show", "plan-free-rev"])
            .assert()
            .success(),
    );
    assert!(
        show_rev.contains("build started — base ") && !show_rev.contains(", plan "),
        "todo show should render plan-free build-started cleanly: {show_rev}"
    );

    // Hold plan-free-rev after verifying plan-free --build-started so runner pickup counts below
    // isolate the irreversible todos.
    tracked.todo([
        "update",
        "plan-free-rev",
        "--hold",
        "--reason",
        "verified",
        "--needs-human",
        "false",
    ]);

    // 2. Task todos refuse --build-started.
    tracked.todo([
        "create",
        "task-no-build",
        "Recurring task.",
        "--kind",
        "task",
        "--approved",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "task-no-build", "--build-started"])
        .assert()
        .failure();

    // 3. Plan-free irreversible change AND unreviewed-plan irreversible change both activate
    //    native IrreversibilityWait on --build-started without plan-reviewer, reflect
    //    needs-sign-off on GitHub, dispatch into work (prep: false, work: true) after sign-off,
    //    and succeed on --build-started after sign-off.
    tracked.todo([
        "create",
        "irr-plan-free",
        "Drop legacy column without formal plan.",
        "--kind",
        "change",
        "--approved",
    ]);
    tracked.todo([
        "stamp",
        "irr-plan-free",
        "--irreversible",
        "true",
        "--reason",
        "drops legacy column",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "irr-plan-free", "--build-started"])
        .assert()
        .failure();

    tracked.todo([
        "create",
        "irr-unreviewed-plan",
        "Drop legacy index with optional unreviewed plan note.",
        "--kind",
        "change",
        "--approved",
    ]);
    tracked.todo([
        "artifacts",
        "write",
        "irr-unreviewed-plan",
        "implementation-plan",
        "Optional design note without plan-reviewer.",
    ]);
    tracked.todo([
        "stamp",
        "irr-unreviewed-plan",
        "--irreversible",
        "true",
        "--reason",
        "drops legacy index",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "irr-unreviewed-plan", "--build-started"])
        .assert()
        .failure();

    // Both sit in waiting_for_human_approval without dispatching while awaiting sign-off.
    tracked.tick();
    assert_eq!(tracked.rt.started_count(), 0);

    // Local human sign-off on irr-unreviewed-plan clears wait -> runner dispatches in work phase
    // even with prep.enabled: false, and --build-started succeeds.
    tracked.todo([
        "stamp",
        "irr-unreviewed-plan",
        "--irreversible-sign-off",
        "--by",
        "human",
        "--session",
        "thread-host:thread-99",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "irr-unreviewed-plan", "--build-started"])
        .assert()
        .success();

    // GitHub owner removes needs-sign-off on irr-plan-free -> runner picks it up in work phase
    // (prep: false, work: true) without plan_review, and --build-started succeeds after sign-off.
    let issue_num = tracked
        .github
        .issues(REPOSITORY)
        .unwrap()
        .into_iter()
        .find(|issue| issue["title"].as_str() == Some("irr-plan-free"))
        .and_then(|issue| issue["number"].as_u64())
        .context("expected issue for irr-plan-free")?;
    let labels = issue_labels(&tracked, issue_num)?;
    assert!(
        labels.contains(&"needs-sign-off".to_owned()),
        "expected needs-sign-off on plan-free irreversible change: {labels:?}"
    );
    tracked
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "admin")
        .unwrap();
    tracked
        .github
        .edit_issue(REPOSITORY, issue_num, |issue| {
            issue.labels.retain(|l| l != "needs-sign-off");
        })
        .unwrap();
    tracked
        .github
        .seed_event(
            REPOSITORY,
            issue_num,
            serde_json::json!({
                "event": "unlabeled",
                "label": {"name": "needs-sign-off"},
                "actor": {"login": "alice", "id": 100, "node_id": "U_100", "type": "User"},
                "created_at": "2026-11-06T12:00:00Z"
            }),
        )
        .unwrap();

    tracked.tick_sweep();
    assert_eq!(
        tracked.rt.started_count(),
        2,
        "both locally and GitHub signed-off continuing-owner changes must dispatch in work phase even with prep autostart disabled"
    );
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "irr-plan-free", "--build-started"])
        .assert()
        .success();

    // Revising preparation after sign-off invalidates sign-off and re-blocks --build-started.
    tracked.todo([
        "artifacts",
        "write",
        "irr-plan-free",
        "input",
        "Revised crossing altering rollback posture.",
    ]);
    tracked
        .env
        .instrukt(tracked.repo.path())
        .args(["todo", "stamp", "irr-plan-free", "--build-started"])
        .assert()
        .failure();
    Ok(())
}
