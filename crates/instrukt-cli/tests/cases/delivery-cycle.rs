//! Native role records exercise one shared work-phase tree through the real CLI.
#![allow(clippy::unwrap_used, reason = "isolated CLI setup")]
use crate::fixtures::work as support;
use crate::fixtures::workflow;
use std::path::PathBuf;
use workflow::Crew;
const SLUG: &str = "add-depth";
struct Worker {
    id: String,
    path: PathBuf,
    assignment: serde_json::Value,
}
fn prepared() -> Crew {
    let crew = Crew::new();
    crew.project
        .create(SLUG, "change", "Keep list depth when parsing.");
    crew.write(SLUG, "implementation-plan", "Track depth in the parser.");
    crew.write(SLUG, "plan-review-findings", "No findings.");
    crew.stamp(SLUG, &["--verdict", "approve", "--phase", "plan_review"]);
    crew.next("work", SLUG);
    crew
}
fn worker(crew: &Crew, role: &str, procedure: Option<&str>) -> Worker {
    let assignment = crew.worker(SLUG, role, procedure);
    Worker {
        id: assignment["session"].as_str().unwrap().into(),
        path: assignment["worktree"].as_str().unwrap().into(),
        assignment,
    }
}
fn stamp(crew: &Crew, w: &Worker, args: &[&str]) -> assert_cmd::assert::Assert {
    crew.project
        .env
        .instrukt(&w.path)
        .env("T3CODE_THREAD_ID", w.id.strip_prefix("t3:").unwrap())
        .args(["todo", "stamp", SLUG])
        .args(args)
        .assert()
}
fn commit(crew: &Crew, w: &Worker, name: &str) {
    std::fs::write(w.path.join(name), name).unwrap();
    crew.project.env.git(&w.path, ["add", name]);
    crew.project
        .env
        .git(&w.path, ["commit", "--quiet", "-m", "role work"]);
}
fn publish(crew: &Crew, w: &Worker) {
    crew.project.env.git(
        &w.path,
        ["push", "--quiet", "origin", "HEAD:add-depth/work"],
    );
    crew.project.repo.git(["fetch", "--quiet", "origin"]);
}
fn setup(crew: &Crew) -> Worker {
    set_up(crew, worker(crew, "setup", None))
}
fn set_up(crew: &Crew, w: Worker) -> Worker {
    commit(crew, &w, "setup.txt");
    stamp(crew, &w, &["--build-started"]).success();
    crew.write(
        SLUG,
        "quality-checklist",
        "Verify shared work and independent review.",
    );
    publish(crew, &w);
    stamp(crew, &w, &["--role-complete"]).success();
    w
}
// spec: project/instrukt/spec/feature/workflow/delivery-cycle UC-DC4
#[test]
fn setup_completion_releases_its_attempt_and_builder_inherits_the_same_tree() {
    let crew = prepared();
    let first = worker(&crew, "setup", None);
    // While its attempt is open, no other one starts in that workspace.
    let concurrent = crew
        .project
        .env
        .instrukt(crew.root())
        .args(["todo", "attempt", SLUG, "--role", "builder"])
        .args(["--procedure", "crew/procedure/build", "--args", SLUG])
        .args(["--brief", "-"])
        .write_stdin("Build beside it.")
        .assert()
        .failure();
    let concurrent = crew.project.env.normalized_stderr(&concurrent);
    insta::assert_snapshot!(support::redact(&concurrent), @"instrukt: an outstanding role attempt blocks changed inputs or another workspace role");
    let setup = set_up(&crew, first);
    let builder = worker(&crew, "builder", Some("crew/procedure/build"));
    assert_eq!(setup.path, builder.path);
    assert!(builder.path.join("setup.txt").is_file());
    insta::assert_snapshot!(crew.project.env.git(&builder.path,["branch","--show-current"]),@"add-depth/work");
}
// spec: project/instrukt/spec/feature/workflow/delivery-cycle UC-DC2
#[test]
fn completion_and_release_are_atomic_and_replay_keeps_one_completion() {
    let crew = prepared();
    setup(&crew);
    let builder = worker(&crew, "builder", Some("crew/procedure/build"));
    commit(&crew, &builder, "fix.txt");
    let first = stamp(&crew, &builder, &["--build-complete"]).success();
    let replay = stamp(&crew, &builder, &["--build-complete"]).success();
    assert_eq!(first.get_output().stdout, replay.get_output().stdout);
    let reviewer = worker(&crew, "build-reviewer", Some("crew/procedure/review-build"));
    assert_eq!(builder.path, reviewer.path);
    assert!(reviewer.path.join("fix.txt").is_file());
    let record = crew.todo(["show", SLUG]);
    insta::assert_snapshot!(
        "completed-shared-attempt",
        support::redact(&crew.project.env.normalized_text(&record))
    );
}
// spec: project/instrukt/spec/feature/workflow/delivery-cycle UC-DC5
#[test]
fn deferrals_release_only_with_current_dispositions() {
    let crew = prepared();
    let deferrer = worker(&crew, "deferrer", Some("crew/procedure/deferrals"));
    stamp(&crew, &deferrer, &["--deferrals-processed"]).failure();
    crew.write(
        SLUG,
        "deferrals",
        "Defer table support; retained for later work.",
    );
    let before = crew.project.env.git(&deferrer.path, ["rev-parse", "HEAD"]);
    stamp(&crew, &deferrer, &["--deferrals-processed"]).success();
    let finalizer = worker(&crew, "finalizer", Some("crew/procedure/finalize"));
    assert_eq!(deferrer.path, finalizer.path);
    assert_eq!(
        before,
        crew.project.env.git(&finalizer.path, ["rev-parse", "HEAD"])
    );
}
// spec: project/instrukt/spec/feature/workflow/delivery-cycle UC-DC7
#[test]
fn stopped_clean_failure_preserves_commits_and_dirty_work_stays_outstanding() {
    let crew = prepared();
    let failed = worker(&crew, "setup", None);
    commit(&crew, &failed, "retained.txt");
    let evidence = serde_json::json!({"session":failed.id,"stopped":true,"source":"native cancelled task result","worktree":failed.path,"branch":"add-depth/work","head":crew.project.env.git(&failed.path,["rev-parse","HEAD"])});
    let resolve = || {
        crew.project
            .env
            .instrukt(crew.root())
            .args([
                "todo",
                "attempt",
                SLUG,
                "--role",
                "setup",
                "--attempt",
                "1",
                "--failed",
                "--reason",
                "native child stopped",
                "--evidence",
                "-",
            ])
            .write_stdin(evidence.to_string())
            .assert()
    };
    std::fs::write(failed.path.join("unfinished.txt"), "recover in place").unwrap();
    resolve().failure();
    std::fs::remove_file(failed.path.join("unfinished.txt")).unwrap();
    resolve().success();
    resolve().success();
    let successor = worker(&crew, "setup", None);
    assert_eq!(failed.path, successor.path);
    assert!(successor.path.join("retained.txt").is_file());
    assert_eq!(successor.assignment["attempt"].as_u64(), Some(2));
}
// spec: project/instrukt/spec/feature/workflow/delivery-cycle UC-DC6
#[test]
fn finalizer_release_precedes_independent_current_review_and_readiness() {
    let crew = prepared();
    let builder = worker(&crew, "builder", Some("crew/procedure/build"));
    commit(&crew, &builder, "built.txt");
    stamp(&crew, &builder, &["--build-complete"]).success();
    let review = worker(&crew, "build-reviewer", Some("crew/procedure/review-build"));
    crew.write(SLUG, "review-findings", "Approve the built candidate.");
    stamp(
        &crew,
        &review,
        &["--verdict", "approve", "--phase", "build_review"],
    )
    .success();
    let finalizer = worker(&crew, "finalizer", Some("crew/procedure/finalize"));
    commit(&crew, &finalizer, "synchronized.txt");
    publish(&crew, &finalizer);
    stamp(&crew, &finalizer, &["--role-complete"]).success();
    stamp(&crew, &finalizer, &["--finalize-ready"]).failure();
    let review = worker(&crew, "build-reviewer", Some("crew/procedure/review-build"));
    crew.write(
        SLUG,
        "review-findings",
        "Independently approve the final candidate.",
    );
    stamp(
        &crew,
        &review,
        &["--verdict", "approve", "--phase", "build_review"],
    )
    .success();
    crew.tier_0_skip(SLUG);
    stamp(&crew, &finalizer, &["--finalize-ready"]).success();
    let before = crew.todo(["show", SLUG]);
    stamp(&crew, &finalizer, &["--finalize-ready"]).success();
    assert_eq!(before, crew.todo(["show", SLUG]));
    assert_eq!(review.path, finalizer.path);
}
// spec: project/instrukt/spec/feature/work/todos UC-TD7
#[test]
fn binding_accepts_exact_native_results_and_refuses_changed_identity_or_placement() {
    let crew = prepared();
    let w = worker(&crew, "setup", None);
    let calls = crew.runtime.calls().len();
    let bind = |id: &str, branch: &str| {
        crew.project
            .env
            .instrukt(crew.root())
            .args([
                "todo",
                "bind",
                SLUG,
                "--role",
                "setup",
                "--attempt",
                "1",
                "--session",
                id,
                "--worktree",
                w.path.to_str().unwrap(),
                "--branch",
                branch,
                "--base",
                w.assignment["base"].as_str().unwrap(),
            ])
            .assert()
    };
    bind(&w.id, "add-depth/work").success();
    bind("t3:another", "add-depth/work").failure();
    bind(&w.id, "another/work").failure();
    assert_eq!(crew.runtime.calls().len(), calls);
}
// spec: project/instrukt/spec/feature/work/todos UC-TD8
#[test]
fn interrupted_native_binding_reuses_its_reservation_until_no_start_is_recorded() {
    let crew = prepared();
    let calls = crew.runtime.calls().len();
    let reserve = || {
        crew.project
            .env
            .instrukt(crew.root())
            .args(["todo", "attempt", SLUG, "--role", "setup", "--brief", "-"])
            .write_stdin("Prepare the shared worktree.")
            .assert()
            .success()
    };
    let first: serde_json::Value = serde_json::from_slice(&reserve().get_output().stdout).unwrap();
    let retry: serde_json::Value = serde_json::from_slice(&reserve().get_output().stdout).unwrap();
    assert_eq!(first["attempt"], retry["attempt"]);
    assert_eq!(first["semantic_key"], retry["semantic_key"]);
    assert_eq!(first["dispatch_allowed"].as_bool(), Some(true));
    assert_eq!(retry["dispatch_allowed"].as_bool(), Some(false));
    let mut expected = first.clone();
    expected["dispatch_allowed"] = false.into();
    assert_eq!(retry, expected);
    crew.project
        .env
        .instrukt(crew.root())
        .args([
            "todo",
            "attempt",
            SLUG,
            "--role",
            "setup",
            "--attempt",
            "1",
            "--not-started",
            "--reason",
            "native task API confirmed rejection before creation",
        ])
        .assert()
        .success();
    let retry: serde_json::Value = serde_json::from_slice(&reserve().get_output().stdout).unwrap();
    assert_eq!(retry["attempt"], first["attempt"]);
    assert_eq!(retry["dispatch_allowed"].as_bool(), Some(true));
    assert_eq!(retry, first);
    assert_eq!(crew.runtime.calls().len(), calls);
}

/// Delivers the todo through its whole cycle: its worktree and branches still
/// stand. Returns the finalizer's worktree and the todo's identity.
fn delivered(crew: &Crew) -> (Worker, String) {
    setup(crew);
    let builder = worker(crew, "builder", Some("crew/procedure/build"));
    commit(crew, &builder, "built.txt");
    publish(crew, &builder);
    stamp(crew, &builder, &["--build-complete"]).success();
    let reviewer = worker(crew, "build-reviewer", Some("crew/procedure/review-build"));
    crew.write(SLUG, "review-findings", "Approve the exact candidate.");
    stamp(
        crew,
        &reviewer,
        &["--verdict", "approve", "--phase", "build_review"],
    )
    .success();
    let finalizer = worker(crew, "finalizer", Some("crew/procedure/finalize"));
    stamp(crew, &finalizer, &["--role-complete"]).success();
    crew.verified(SLUG, "pass");
    stamp(crew, &finalizer, &["--finalize-ready"]).success();
    let candidate = crew.project.env.git(&finalizer.path, ["rev-parse", "HEAD"]);
    crew.project
        .repo
        .git(["merge", "--quiet", "--ff-only", "add-depth/work"]);
    crew.project.repo.git(["push", "--quiet", "origin", "main"]);
    let identity = crew
        .todo(["show", SLUG])
        .lines()
        .find_map(|line| line.strip_prefix("identity: ").map(str::to_owned))
        .unwrap();
    crew.todo(["deliver", SLUG, "--commit", &candidate]);
    crew.project.env.run(crew.root(), ["sync"]).success();
    (finalizer, identity)
}

// spec: project/instrukt/spec/feature/workflow/delivery-cycle UC-DC8
#[test]
fn the_runner_removes_a_delivered_worktree_and_branch_once_no_uncommitted_change_holds_them() {
    let crew = prepared();
    let (finalizer, identity) = delivered(&crew);
    // The retained session bindings and attempts, as the record shows them.
    let retained = || {
        let shown = crew.todo(["show", &format!("{SLUG}@{identity}")]);
        let start = shown.find("\nsessions:\n").unwrap();
        let end = shown[start + 1..].find("\nartifacts:").unwrap() + start + 1;
        shown[start..end].to_owned()
    };
    let bound = retained();
    let cleanup = || {
        let out = crew
            .project
            .env
            .run(crew.root(), ["todo", "work", SLUG])
            .success();
        support::redact(&crew.project.env.normalized_stdout(&out))
    };
    let threads = crew.runtime.thread_calls();
    let tick = || crew.project.env.run(crew.root(), ["tick"]).success();

    std::fs::write(finalizer.path.join("uncommitted.txt"), "preserve").unwrap();
    tick();
    assert!(finalizer.path.join("uncommitted.txt").is_file());
    insta::assert_snapshot!("cleanup-dirty-worktree-owed", cleanup());

    std::fs::remove_file(finalizer.path.join("uncommitted.txt")).unwrap();
    tick();
    insta::assert_snapshot!("cleanup-complete", cleanup());
    assert!(!finalizer.path.exists());
    assert_eq!(
        crew.project
            .repo
            .git([
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads/add-depth/work",
                "refs/remotes/origin/add-depth/work"
            ])
            .lines()
            .count(),
        0
    );
    assert!(
        crew.project
            .env
            .git(&crew.origin, ["branch", "--list", "add-depth/work"])
            .is_empty()
    );
    assert_eq!(crew.runtime.thread_calls(), threads);
    assert_eq!(retained(), bound);
}

// spec: project/instrukt/spec/feature/workflow/delivery-cycle UC-DC9
#[test]
fn fast_track_bug_reaches_finalize_ready_without_plan_setup_or_finalizer_and_enforces_three_invariants()
 {
    let crew = Crew::new();
    let slug = "quick-fix";
    crew.project
        .create(slug, "change", "Fix off-by-one in small parser helper.");
    // Enter single <slug>/work worktree directly: no implementation-plan, no setup, no quality-checklist!
    let ledger_out = crew.next("work", slug);
    insta::assert_snapshot!(support::redact(&crew.project.env.normalized_text(&ledger_out)), @r#"
        pickup: claimed by this session
        todo: quick-fix (demo) [change · active]
        claim: held by t3:lead-1
        workspace:
          branch: quick-fix/work
          worktree: [TMP]/team-quick-fix-work (clean)
          worktree head: <commit 1>
          branch head: <commit 1>
        active attempts:
          todo-lead/1 (Driver): t3:lead-1
        artifacts:
          input (v1): <digest 1>
        reviews:
          none
        gates:
          interference lock: free
          prd approval: not required
          handoff gate: blocked (workspace, local and published heads differ; no independent build_review approve stamp; no verification disposition recorded (a pass, tier_0_skip or hotfix_deferred is owed at this commit))
        "#);

    // Dispatch builder directly in <slug>/work.
    let builder_assignment = crew.worker(slug, "builder", Some("crew/procedure/build"));
    let builder_id = builder_assignment["session"].as_str().unwrap().to_owned();
    let builder_path = PathBuf::from(builder_assignment["worktree"].as_str().unwrap());

    // Commit fix, push, and complete builder atomically.
    std::fs::write(
        builder_path.join("fix.rs"),
        "pub fn ok() -> bool { true }\n",
    )
    .unwrap();
    crew.project.env.git(&builder_path, ["add", "fix.rs"]);
    crew.project.env.git(
        &builder_path,
        ["commit", "--quiet", "-m", "fix: off-by-one"],
    );
    crew.project.env.git(
        &builder_path,
        ["push", "--quiet", "origin", "HEAD:quick-fix/work"],
    );
    crew.project.repo.git(["fetch", "--quiet", "origin"]);
    crew.project
        .env
        .instrukt(&builder_path)
        .env("T3CODE_THREAD_ID", builder_id.strip_prefix("t3:").unwrap())
        .args(["todo", "stamp", slug, "--build-complete"])
        .assert()
        .success();

    // Invariant 2 (no self-approval): orchestrator cannot finalize without independent APPROVE.
    let unreviewed = crew
        .project
        .env
        .instrukt(&builder_path)
        .env("T3CODE_THREAD_ID", "lead-1")
        .args(["todo", "stamp", slug, "--finalize-ready"])
        .assert()
        .failure();
    let unreviewed_err = String::from_utf8_lossy(&unreviewed.get_output().stderr);
    insta::assert_snapshot!(support::redact(&crew.project.env.normalized_text(&unreviewed_err)), @"instrukt: readiness requires an independent reviewer's APPROVE stamp bound to this exact commit SHA and current review-findings");

    // Independent build-reviewer approves exact HEAD.
    let reviewer_assignment =
        crew.worker(slug, "build-reviewer", Some("crew/procedure/review-build"));
    let reviewer_id = reviewer_assignment["session"].as_str().unwrap().to_owned();
    let reviewer_path = PathBuf::from(reviewer_assignment["worktree"].as_str().unwrap());
    crew.write(slug, "review-findings", "Independent full-depth approval.");
    crew.project
        .env
        .instrukt(&reviewer_path)
        .env("T3CODE_THREAD_ID", reviewer_id.strip_prefix("t3:").unwrap())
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

    // The handoff gate's second half: no verification disposition admits it yet.
    let undisposed = crew
        .project
        .env
        .instrukt(&builder_path)
        .env("T3CODE_THREAD_ID", "lead-1")
        .args(["todo", "stamp", slug, "--finalize-ready"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "fast-track-disposition-owed",
        support::redact(&crew.project.env.normalized_stderr(&undisposed))
    );
    // The orchestrator judges the bounded change Tier 0 and records the skip.
    assert_eq!(crew.workspace(slug), builder_path);
    crew.tier_0_skip(slug);

    // While an attempt is open in the workspace, the handoff is refused.
    let finalize = || {
        crew.project
            .env
            .instrukt(&builder_path)
            .env("T3CODE_THREAD_ID", "lead-1")
            .args(["todo", "stamp", slug, "--finalize-ready"])
            .assert()
    };
    let verifier = crew.worker(slug, "verifier", Some("crew/procedure/verify"));
    let refused = crew.project.env.normalized_stderr(&finalize().failure());
    insta::assert_snapshot!(support::redact(&refused), @"instrukt: outstanding workspace attempt blocks readiness");
    let verifier = verifier["session"].as_str().unwrap();
    crew.project
        .env
        .instrukt(&builder_path)
        .env("T3CODE_THREAD_ID", verifier.strip_prefix("t3:").unwrap())
        .args(["todo", "stamp", slug, "--verification", "pass"])
        .assert()
        .success();

    // Claim-holding orchestrator stamps --finalize-ready directly (no separate finalizer needed).
    finalize().success();

    let shown_json: serde_json::Value =
        serde_json::from_str(&crew.todo(["show", slug, "--json"])).unwrap();
    assert_eq!(
        shown_json["ledger"]["gates"]["integrate_review_gate"]["status"],
        "ready"
    );
    assert_eq!(
        shown_json["ledger"]["gates"]["integrate_review_gate"]["finalize_stamped"],
        true
    );

    // Kickback at the same head resets finalize_stamped so the handoff no longer stands.
    crew.project
        .env
        .instrukt(&builder_path)
        .env("T3CODE_THREAD_ID", "lead-1")
        .args([
            "todo",
            "stamp",
            slug,
            "--kickback",
            "--reason",
            "CI failed on integrate",
        ])
        .assert()
        .success();
    let after_kickback: serde_json::Value =
        serde_json::from_str(&crew.todo(["show", slug, "--json"])).unwrap();
    assert_eq!(
        after_kickback["ledger"]["gates"]["integrate_review_gate"]["finalize_stamped"],
        false
    );
    assert!(after_kickback["ledger"]["finalize_ready_commit"].is_null());
}

/// A built candidate of `SLUG`, published and independently approved at its
/// exact head: the builder, whose attempt is released.
fn approved_candidate(crew: &Crew) -> Worker {
    let builder = worker(crew, "builder", Some("crew/procedure/build"));
    commit(crew, &builder, "built.txt");
    publish(crew, &builder);
    stamp(crew, &builder, &["--build-complete"]).success();
    let reviewer = worker(crew, "build-reviewer", Some("crew/procedure/review-build"));
    crew.write(SLUG, "review-findings", "Approve the exact candidate.");
    stamp(
        crew,
        &reviewer,
        &["--verdict", "approve", "--phase", "build_review"],
    )
    .success();
    builder
}

/// `todo stamp SLUG <args>` by the claim-holding orchestrator `lead-1`,
/// from the shared worktree.
fn lead(crew: &Crew, args: &[&str]) -> assert_cmd::assert::Assert {
    crew.project
        .env
        .instrukt(&crew.workspace(SLUG))
        .env("T3CODE_THREAD_ID", "lead-1")
        .args(["todo", "stamp", SLUG])
        .args(args)
        .assert()
}

fn ledger(crew: &Crew) -> serde_json::Value {
    let shown: serde_json::Value =
        serde_json::from_str(&crew.todo(["show", SLUG, "--json"])).unwrap();
    shown["ledger"].clone()
}

// spec: project/instrukt/spec/feature/workflow/delivery-cycle UC-DC1
#[test]
fn readiness_stamp_and_finalized_event_identify_the_approved_head() {
    let crew = prepared();
    let builder = approved_candidate(&crew);
    crew.tier_0_skip(SLUG);
    let head = crew.project.env.git(&builder.path, ["rev-parse", "HEAD"]);
    assert!(
        crew.project
            .env
            .git(&builder.path, ["status", "--porcelain"])
            .is_empty()
    );

    lead(&crew, &["--finalize-ready"]).success();
    let recorded = ledger(&crew);
    assert_eq!(recorded["finalize_ready_commit"], head.as_str());
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        crew.project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let revision: String = db.query_row(
        "SELECT json_extract(payload, '$.revision') FROM events WHERE name = 'workflow.finalized' AND json_extract(payload, '$.todo') = ?1",
        [SLUG],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(recorded["finalize_ready_commit"], revision.as_str());
}

// spec: project/instrukt/spec/feature/workflow/delivery-cycle UC-DC10
#[test]
fn only_an_independent_verifiers_pass_accounts_for_live_behavior_at_handoff() {
    let crew = prepared();
    let builder = approved_candidate(&crew);
    let head = crew.project.env.git(&builder.path, ["rev-parse", "HEAD"]);

    // No disposition is current for the approved commit: readiness is refused.
    let refused = lead(&crew, &["--finalize-ready"]).failure();
    insta::assert_snapshot!(
        "disposition-owed",
        support::redact(&crew.project.env.normalized_stderr(&refused))
    );
    assert_eq!(
        ledger(&crew)["gates"]["integrate_review_gate"]["status"],
        "blocked"
    );

    // A pass from the orchestrator or from the change's writer records nothing.
    crew.write(SLUG, "verification-findings", "Live run passed.");
    let before = crew.todo(["show", SLUG]);
    let orchestrator = lead(&crew, &["--verification", "pass"]).failure();
    insta::assert_snapshot!(
        "orchestrator-pass-refused",
        support::redact(&crew.project.env.normalized_stderr(&orchestrator))
    );
    let writer = stamp(&crew, &builder, &["--verification", "pass"]).failure();
    insta::assert_snapshot!(
        "writer-pass-refused",
        support::redact(&crew.project.env.normalized_stderr(&writer))
    );
    assert_eq!(crew.todo(["show", SLUG]), before);

    // An independent verifier's pass releases its attempt and admits handoff.
    let verifier = worker(&crew, "verifier", Some("crew/procedure/verify"));
    assert_eq!(verifier.path, builder.path);
    let first = stamp(&crew, &verifier, &["--verification", "pass"]).success();
    let replay = stamp(&crew, &verifier, &["--verification", "pass"]).success();
    assert_eq!(first.get_output().stdout, replay.get_output().stdout);
    let verified = ledger(&crew);
    assert!(verified["gates"]["active_workspace_attempt"].is_null());
    assert_eq!(verified["verification"]["disposition"], "pass");
    assert_eq!(verified["verification"]["commit"], head.as_str());
    assert_eq!(verified["verification"]["role"], "verifier");
    assert_eq!(verified["verification"]["binding"], "current");
    assert_eq!(
        verified["gates"]["integrate_review_gate"]["status"],
        "ready"
    );
    lead(&crew, &["--finalize-ready"]).success();
    assert_eq!(ledger(&crew)["finalize_ready_commit"], head.as_str());
}

// spec: project/instrukt/spec/feature/workflow/preparation UC-PR4
#[test]
fn feature_blocks_finalize_ready_until_configured_prd_approval_is_recorded() {
    let crew = Crew::new();
    let slug = "gated-feature";
    crew.project
        .create(slug, "feature", "Add multi-level heading anchor links.");
    let wt = crew.workspace(slug);
    crew.next("work", slug);
    crew.write(slug, "prd", "Headings receive stable slug anchors.");
    crew.write(slug, "prd-review-findings", "PRD reviewed and approved.");

    // Invariant 3: before independent prd_review, --build-started and direct --prd-approved are refused.
    let unreviewed_build = crew
        .project
        .env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", "lead-1")
        .args(["todo", "stamp", slug, "--build-started"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&unreviewed_build.get_output().stderr)
            .contains("current independent `prd_review` verdict `approve`")
    );
    // Self-review by the claimant/PRD writer is refused.
    crew.project
        .env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", "lead-1")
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

    // Independent prd-reviewer approves the current PRD and findings.
    crew.stamp_as(
        "prd-reviewer-1",
        slug,
        &["--verdict", "approve", "--phase", "prd_review"],
    );

    // Invariant 3: without human PRD approval, both --build-started and --finalize-ready are refused.
    let build_refused = crew
        .project
        .env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", "lead-1")
        .args(["todo", "stamp", slug, "--build-started"])
        .assert()
        .failure();
    let build_err = String::from_utf8_lossy(&build_refused.get_output().stderr);
    insta::assert_snapshot!(support::redact(&crew.project.env.normalized_text(&build_err)), @"instrukt: PRD approval is required before implementation or finalization; record it with `instrukt todo stamp gated-feature --prd-approved --by human`");

    let finalize_refused = crew
        .project
        .env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", "lead-1")
        .args(["todo", "stamp", slug, "--finalize-ready"])
        .assert()
        .failure();
    let finalize_err = String::from_utf8_lossy(&finalize_refused.get_output().stderr);
    insta::assert_snapshot!(support::redact(&crew.project.env.normalized_text(&finalize_err)), @"instrukt: PRD approval is required before implementation or finalization; record it with `instrukt todo stamp gated-feature --prd-approved --by human`");

    // Once human PRD approval is stamped after the independent review,
    // --build-started succeeds and the builder reservation is admitted.
    crew.stamp(slug, &["--prd-approved", "--by", "human"]);
    crew.todo_in(&wt, ["stamp", slug, "--build-started"]);
    let builder_assignment = crew.worker(slug, "builder", Some("crew/procedure/build"));
    assert_eq!(builder_assignment["role"], "builder");

    // Any other todo that carries a PRD is gated by the same rule.
    let other = "change-with-prd";
    crew.project
        .create(other, "change", "Refactor with explicit PRD.");
    crew.write(other, "prd", "Explicit PRD for change todo.");
    let refused = crew
        .project
        .env
        .instrukt(&crew.workspace(other))
        .env("T3CODE_THREAD_ID", "lead-1")
        .args(["todo", "stamp", other, "--build-started"])
        .assert()
        .failure();
    insta::assert_snapshot!(support::redact(&crew.project.env.normalized_stderr(&refused)), @"instrukt: PRD approval is required before implementation or finalization; a current independent `prd_review` verdict `approve` is required first (no `prd_review` verdict is recorded), then record human approval with `instrukt todo stamp change-with-prd --prd-approved --by human`");
}

#[test]
fn task_preparer_child_attempt_completes_without_worktree_and_task_firing_requires_approval() {
    let crew = Crew::new();
    let slug = "daily-check";
    crew.project
        .create(slug, "task", "Check daily build health.");
    // Deliberate pickup on a task creates no worktree.
    let out = crew
        .project
        .env
        .instrukt(crew.root())
        .args(["todo", "work", slug])
        .assert()
        .success();
    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    insta::assert_snapshot!(support::redact(&crew.project.env.normalized_text(&stdout)), @r#"
        pickup: claimed by this session
        todo: daily-check (demo) [task · active]
        claim: held by t3:lead-1
        workspace:
          worktree: none
        artifacts:
          input (v1): <digest 1>
        reviews:
          none
        gates:
          interference lock: free
          prd approval: not required
          task approval: pending human approval (no artifact yet)
          handoff gate: blocked (worktree not present; workspace, local and published heads differ; no independent build_review approve stamp)
        "#);

    // Reserve and bind a worktree-less task-preparer child attempt.
    let reserved = crew
        .project
        .env
        .instrukt(crew.root())
        .args([
            "todo",
            "attempt",
            slug,
            "--role",
            "task-preparer",
            "--procedure",
            "crew/procedure/prepare-task",
            "--args",
            slug,
            "--brief",
            "-",
            "--json",
        ])
        .write_stdin("Draft task-plan.")
        .assert()
        .success();
    let assignment: serde_json::Value =
        serde_json::from_slice(&reserved.get_output().stdout).unwrap();
    assert!(assignment.get("worktree").is_none());
    assert!(assignment.get("branch").is_none());
    assert!(assignment.get("base").is_none());

    crew.project
        .env
        .instrukt(crew.root())
        .args([
            "todo",
            "bind",
            slug,
            "--role",
            "task-preparer",
            "--attempt",
            &assignment["attempt"].as_u64().unwrap().to_string(),
            "--session",
            "t3:task-prep-1",
        ])
        .assert()
        .success();

    // Child drafts task-plan and stamps --role-complete without a worktree.
    crew.project
        .env
        .instrukt(crew.root())
        .env("T3CODE_THREAD_ID", "task-prep-1")
        .args([
            "todo",
            "artifacts",
            "write",
            slug,
            "task-plan",
            "Run daily health check.",
        ])
        .assert()
        .success();
    crew.project
        .env
        .instrukt(crew.root())
        .env("T3CODE_THREAD_ID", "task-prep-1")
        .args(["todo", "stamp", slug, "--role-complete"])
        .assert()
        .success();

    // Invariant 3: --task-firing-started is refused before a human approved the task plan.
    let unapproved_firing = crew
        .project
        .env
        .instrukt(crew.root())
        .args(["todo", "stamp", slug, "--task-firing-started"])
        .assert()
        .failure();
    let err = String::from_utf8_lossy(&unapproved_firing.get_output().stderr);
    insta::assert_snapshot!(support::redact(&crew.project.env.normalized_text(&err)), @"instrukt: task approval is required before starting a task firing; record it with `instrukt todo stamp daily-check --task-approved --by human`");
}

#[test]
fn todo_show_json_matches_todo_work_json_for_prerequisite_grounding() {
    let crew = Crew::new();
    // 1. Prerequisite grounding parity between `todo show --json` and `todo work --json`.
    crew.project
        .create("prereq-base", "change", "Base prerequisite change.");
    crew.project
        .env
        .instrukt(crew.root())
        .args([
            "todo",
            "create",
            "dep-child",
            "Depends on prereq-base.",
            "--kind",
            "change",
            "--after",
            "prereq-base",
            "--approved",
        ])
        .assert()
        .success();
    crew.write(
        "dep-child",
        "implementation-plan",
        "Plan grounded on prereq-base.",
    );
    let show_json: serde_json::Value =
        serde_json::from_str(&crew.todo(["show", "dep-child", "--json"])).unwrap();
    let work_out = crew
        .project
        .env
        .instrukt(&crew.workspace("dep-child"))
        .args([
            "todo",
            "work",
            "dep-child",
            "--json",
            "--placement-evidence",
            "-",
        ])
        .write_stdin(crate::fixtures::runtime::placement_evidence(
            &crew.project.env,
            &crate::fixtures::runtime::NativePlacement {
                cwd: &crew.workspace("dep-child"),
                slug: "dep-child",
                role: "todo-lead",
                session: "lead-1",
            },
        ))
        .assert()
        .success();
    let work_json: serde_json::Value =
        serde_json::from_slice(&work_out.get_output().stdout).unwrap();
    assert_eq!(
        show_json["ledger"]["artifacts"], work_json["ledger"]["artifacts"],
        "todo show --json and todo work --json must agree on artifact drift/grounding"
    );
}
