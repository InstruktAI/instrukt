//! `project/instrukt/spec/feature/workflow/integration-gate`: what
//! instrukt contributes to integration. The standing integrator — here the
//! fake runtime's session — is woken with finalized work, with its exact
//! candidate's verification result read from GitHub, with the decision that
//! the project has no CI taken from the canonical branch's head. Preparation
//! head approval is covered by preparation.rs. The test plays the integrator's
//! git steps between wake-ups, as the integrate procedure prescribes.
#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::common;
use crate::fixtures::documented;
use crate::fixtures::flavor;
use crate::fixtures::work;
use common::github::{CheckRun, Conclusion, StatusState};
use flavor::{REPOSITORY, Tracked};
macro_rules! log_snapshot {
    ($name:literal,$value:expr $(,)?) => {
        insta::assert_snapshot!($name, work::redact(&$value));
    };
}

/// The integrator's session, started for the first event.
const INTEGRATOR: &str = "s3";

/// A project with CI on its canonical head (when `ci`), whose developer
/// finalized `tidy-imports` on its work branch; the first wake-up started
/// the standing integrator, which then parked.
fn finalized(ci: bool) -> Tracked {
    let project = Tracked::integrating();
    if ci {
        project
            .github
            .set_status(REPOSITORY, &project.repo.head(), "ci", StatusState::Success);
    }
    project.todo([
        "create",
        "tidy-imports",
        "Sort the imports of every module.",
        "--kind",
        "change",
        "--approved",
    ]);
    project.todo([
        "artifacts",
        "write",
        "tidy-imports",
        "implementation-plan",
        "Sort imports and preserve behavior.",
    ]);
    project.todo([
        "artifacts",
        "write",
        "tidy-imports",
        "plan-review-findings",
        "Approved plan.",
    ]);
    project
        .env
        .instrukt(project.repo.path())
        .env("T3CODE_THREAD_ID", "plan-reviewer")
        .args([
            "todo",
            "stamp",
            "tidy-imports",
            "--verdict",
            "approve",
            "--phase",
            "plan_review",
        ])
        .assert()
        .success();
    project
        .env
        .instrukt(project.repo.path())
        .env("T3CODE_THREAD_ID", "lead")
        .args(["todo", "work", "tidy-imports"])
        .assert()
        .success();
    let start = |procedure: &str| {
        let (role, id) = if procedure.ends_with("finalize") {
            ("finalizer", "s1")
        } else {
            ("build-reviewer", "s2")
        };
        project.native_worker("tidy-imports", role, procedure, "lead", id)
    };
    let finalizer = start("acme/procedure/finalize");
    let path = std::path::Path::new(finalizer["worktree"].as_str().unwrap());
    std::fs::create_dir_all(path.join("src")).unwrap();
    std::fs::write(path.join("src/lib.rs"), "// sorted\n").unwrap();
    project.env.git(path, ["add", "src/lib.rs"]);
    project.env.git(
        path,
        ["commit", "--quiet", "-m", "refactor: sort the imports"],
    );
    project.env.git(
        path,
        ["push", "--quiet", "origin", "HEAD:tidy-imports/work"],
    );
    project.repo.git(["fetch", "--quiet", "origin"]);
    project
        .env
        .instrukt(path)
        .env("T3CODE_THREAD_ID", "s1")
        .args(["todo", "stamp", "tidy-imports", "--role-complete"])
        .assert()
        .success();
    let reviewer = start("acme/procedure/review-build");
    project.todo([
        "artifacts",
        "write",
        "tidy-imports",
        "review-findings",
        "Approve the finalized imports.",
    ]);
    project
        .env
        .instrukt(std::path::Path::new(reviewer["worktree"].as_str().unwrap()))
        .env("T3CODE_THREAD_ID", "s2")
        .args([
            "todo",
            "stamp",
            "tidy-imports",
            "--verdict",
            "approve",
            "--phase",
            "build_review",
        ])
        .assert()
        .success();
    // The claim-holding orchestrator judges the refactor Tier 0.
    project.todo([
        "artifacts",
        "write",
        "tidy-imports",
        "verification-findings",
        "Tier 0: import order only.",
    ]);
    project
        .env
        .instrukt(path)
        .env("T3CODE_THREAD_ID", "lead")
        .args([
            "todo",
            "stamp",
            "tidy-imports",
            "--verification",
            "tier_0_skip",
        ])
        .assert()
        .success();
    project
        .env
        .instrukt(path)
        .env("T3CODE_THREAD_ID", "s1")
        .args(["todo", "stamp", "tidy-imports", "--finalize-ready"])
        .assert()
        .success();
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        3,
        "the finalizer, reviewer and integrator started"
    );
    project.rt.set_status(INTEGRATOR, "ended ok");
    project
}

/// The integrator pushes `commit` to `integrate` as its candidate.
fn push_candidate(project: &Tracked, commit: &str) {
    project.repo.git([
        "push",
        "--quiet",
        "--force",
        "origin",
        &format!("{commit}:refs/heads/integrate"),
    ]);
}

/// The work branch's head.
fn work_head(project: &Tracked) -> String {
    project.repo.git(["rev-parse", "tidy-imports/work"])
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG1
#[test]
fn a_repaired_candidate_is_reported_by_its_own_result_never_the_earlier_ones() {
    let project = finalized(true);
    log_snapshot!(
        "integrator-started-for-finalized-work",
        work::redact(&project.rt.opening(INTEGRATOR))
    );
    let failed = work_head(&project);
    push_candidate(&project, &failed);
    project.github.set_check_run(
        REPOSITORY,
        &failed,
        "test",
        CheckRun::Completed(Conclusion::Failure),
    );
    project.tick();
    assert_eq!(project.rt.sent_count(INTEGRATOR), 1);
    project.rt.set_status(INTEGRATOR, "ended ok");

    // The integrator makes a trivial fix and pushes the repaired candidate;
    // the failed one keeps its red result.
    let path = project.env.path("native-tidy-imports");
    std::fs::write(path.join("src/lib.rs"), "// sorted, fixed\n").unwrap();
    project.env.git(&path, ["add", "src/lib.rs"]);
    project.env.git(
        &path,
        ["commit", "--quiet", "-m", "fix: keep the module compiling"],
    );
    let repaired = project.env.git(&path, ["rev-parse", "HEAD"]);
    push_candidate(&project, &repaired);
    project.tick();
    assert_eq!(
        project.rt.sent_count(INTEGRATOR),
        1,
        "the repaired candidate is pending"
    );
    project
        .github
        .set_check_run(REPOSITORY, &repaired, "test", CheckRun::InProgress);
    project.tick();
    assert_eq!(
        project.rt.sent_count(INTEGRATOR),
        1,
        "the repaired candidate's CI is still running"
    );

    project.github.set_check_run(
        REPOSITORY,
        &repaired,
        "test",
        CheckRun::Completed(Conclusion::Success),
    );
    project.tick();

    assert_eq!(project.rt.sent_count(INTEGRATOR), 2);
    log_snapshot!(
        "red-then-repaired",
        format!(
            "{}\n---\n{}",
            project.rt.sent(INTEGRATOR, 1),
            project.rt.sent(INTEGRATOR, 2)
        )
        .replace(&failed, "<failed candidate>")
        .replace(&repaired, "<repaired candidate>")
    );
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG1
#[test]
fn without_ci_on_the_canonical_head_the_integrator_is_told_to_verify_locally() {
    let project = finalized(false);
    let candidate = work_head(&project);
    push_candidate(&project, &candidate);

    project.tick();

    assert_eq!(project.rt.sent_count(INTEGRATOR), 1);
    log_snapshot!(
        "no-ci",
        project
            .rt
            .sent(INTEGRATOR, 1)
            .replace(&candidate, "<candidate>")
    );
}

/// The integrator promotes `commit`: local main fast-forwards to it and
/// it is pushed as remote canonical main.
fn promote(project: &Tracked, commit: &str) {
    project.repo.git(["merge", "--quiet", "--ff-only", commit]);
    project.repo.git(["push", "--quiet", "origin", "main"]);
}

/// A commit on local main touching `file`, not yet pushed.
fn commit_on_main(project: &Tracked, file: &str) -> String {
    project.repo.write(file, "a delivery\n");
    project.repo.commit("feat: another delivery")
}

/// `finalized(true)` with its delivery promoted and main's CI on it red;
/// the integrator was woken with that failure.
fn failing_main() -> (Tracked, String) {
    let project = finalized(true);
    let delivered = work_head(&project);
    promote(&project, &delivered);
    project
        .github
        .set_status(REPOSITORY, &delivered, "ci", StatusState::Failure);
    project.tick();
    (project, delivered)
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG2
#[test]
fn a_failing_canonical_head_wakes_the_integrator_with_that_commit_once() {
    let (project, delivered) = failing_main();
    project.tick();

    assert_eq!(project.rt.sent_count(INTEGRATOR), 1, "reported once");
    log_snapshot!(
        "main-failing",
        project
            .rt
            .sent(INTEGRATOR, 1)
            .replace(&delivered, "<failing head>")
    );
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG2
#[test]
fn a_revert_is_woken_with_its_own_result_never_the_reverted_deliverys() {
    let (project, delivered) = failing_main();
    project.rt.set_status(INTEGRATOR, "ended ok");

    // The integrator pushes a revert of the delivery for integration.
    project
        .repo
        .git(["checkout", "--quiet", "-b", "revert-tidy-imports"]);
    project.repo.git(["revert", "--no-edit", &delivered]);
    let revert = project.repo.head();
    project.repo.git(["checkout", "--quiet", "main"]);
    push_candidate(&project, &revert);
    project.tick();
    assert_eq!(
        project.rt.sent_count(INTEGRATOR),
        1,
        "the revert's CI is still running"
    );

    project.github.set_check_run(
        REPOSITORY,
        &revert,
        "test",
        CheckRun::Completed(Conclusion::Success),
    );
    project.tick();

    assert_eq!(project.rt.sent_count(INTEGRATOR), 2);
    log_snapshot!(
        "revert-candidate",
        project
            .rt
            .sent(INTEGRATOR, 2)
            .replace(&revert, "<revert>")
            .replace(&delivered, "<reverted delivery>")
    );
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG2
#[test]
fn a_red_result_on_a_commit_main_has_moved_past_is_not_reported() {
    let project = finalized(true);
    let earlier = work_head(&project);
    promote(&project, &earlier);
    let latest = commit_on_main(&project, "later.md");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    project
        .github
        .set_status(REPOSITORY, &latest, "ci", StatusState::Success);

    // The earlier commit's CI reports red only after main moved past it.
    project
        .github
        .set_status(REPOSITORY, &earlier, "ci", StatusState::Failure);
    project.tick();

    assert_eq!(project.rt.sent_count(INTEGRATOR), 0);
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG2
#[test]
fn each_new_failing_head_is_reported_afresh() {
    let (project, delivered) = failing_main();
    project.rt.set_status(INTEGRATOR, "ended ok");
    let next = commit_on_main(&project, "next.md");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    project
        .github
        .set_status(REPOSITORY, &next, "ci", StatusState::Failure);

    project.tick();

    assert_eq!(project.rt.sent_count(INTEGRATOR), 2);
    log_snapshot!(
        "new-failing-head",
        project
            .rt
            .sent(INTEGRATOR, 2)
            .replace(&next, "<new failing head>")
            .replace(&delivered, "<earlier failing head>")
    );
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG2
#[test]
fn the_remotes_current_head_is_judged_even_when_this_checkout_never_fetched_it() {
    let project = finalized(true);
    let old_head = project.repo.head();
    // Another checkout pushes a new head of main; this one never fetches.
    let other = project
        .env
        .clone_repo(&project.env.path("demo-origin.git"), "other-checkout");
    other.write("OTHER.md", "a delivery from elsewhere\n");
    let new_head = other.commit("feat: a delivery from another checkout");
    other.git(["push", "--quiet", "origin", "main"]);
    project
        .github
        .set_status(REPOSITORY, &old_head, "ci", StatusState::Failure);
    project
        .github
        .set_status(REPOSITORY, &new_head, "ci", StatusState::Failure);

    project.tick();

    assert_eq!(project.rt.sent_count(INTEGRATOR), 1);
    log_snapshot!(
        "remote-current-head-failing",
        project
            .rt
            .sent(INTEGRATOR, 1)
            .replace(&new_head, "<remote's current head>")
            .replace(&old_head, "<this checkout's stale head>")
    );
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG4
#[test]
fn a_tick_publishes_contracts_integrated_on_another_computer() {
    use instrukt_core::{home::Home, ids::ProjectSlug, publication::PublishedRecord};
    use std::time::Duration;
    let p = Tracked::new(false); // todos on, events off: maintenance still runs.
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_instrukt"),
        p.env.path("runtime-bin/instrukt"),
    )
    .unwrap();
    p.env.run(p.repo.path(), ["hooks", "install"]).success();
    let other = p
        .env
        .clone_repo(&p.env.path("demo-origin.git"), "integrator");
    other.write(
        "docs/project/concept/remote-contract.md",
        &documented::snippet(
            "concept",
            "Remote contract",
            "A reviewed integrated contract.",
            "",
            &[],
            "The new contract is available before build.\n",
        ),
    );
    let delivered = other.commit("integrator: publish reviewed contract");
    other.git(["push", "--quiet", "origin", "main"]);
    assert_ne!(p.repo.head(), delivered);
    p.tick();
    assert_eq!(p.repo.head(), delivered);
    let home = Home::at_user_home(p.env.home().to_path_buf());
    let slug = ProjectSlug::parse("demo").unwrap();
    crate::common::wait_until("post-merge publication", Duration::from_secs(30), || {
        !PublishedRecord::load(&home, &slug)
            .unwrap()
            .is_none_or(|r| r.commit.as_str() != delivered)
    });
    let out = p
        .env
        .run(
            p.repo.path(),
            ["docs", "get", "project/demo/concept/remote-contract"],
        )
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).replace(
        p.env.path("").to_str().unwrap().trim_end_matches('/'),
        "[TMP]",
    );
    insta::assert_snapshot!("contracts-from-other-computer", text);
    assert_eq!(p.rt.started_count(), 0);
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG4
#[test]
fn a_tick_preserves_a_dirty_canonical_checkout_and_retries_after_clearance() {
    let p = Tracked::new(false);
    let old = p.repo.head();
    let other = p
        .env
        .clone_repo(&p.env.path("demo-origin.git"), "integrator");
    other.write("integrated.txt", "green");
    let delivered = other.commit("integrator: promote candidate");
    other.git(["push", "--quiet", "origin", "main"]);
    p.repo.write("uncommitted.txt", "owned by another session");
    p.tick();
    assert_eq!(p.repo.head(), old);
    assert_eq!(
        std::fs::read(p.repo.path().join("uncommitted.txt")).unwrap(),
        b"owned by another session"
    );
    let log = std::fs::read_to_string(p.env.log_dir().join("tick.log")).unwrap();
    let lines = log
        .lines()
        .filter(|l| l.contains("event=canonical_checkout_sync_failed"))
        .map(|l| {
            l.split_once(' ')
                .unwrap()
                .1
                .replace(p.repo.path().to_str().unwrap(), "[PROJECT]")
        })
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!("dirty-main-sync-refused", lines);
    std::fs::remove_file(p.repo.path().join("uncommitted.txt")).unwrap();
    p.tick();
    assert_eq!(p.repo.head(), delivered);
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG4
#[test]
fn a_tick_preserves_diverged_local_history_instead_of_forcing_main() {
    let p = Tracked::new(false);
    let other = p
        .env
        .clone_repo(&p.env.path("demo-origin.git"), "integrator");
    other.write("remote.txt", "green");
    let delivered = other.commit("integrator: promote candidate");
    other.git(["push", "--quiet", "origin", "main"]);
    p.repo.write("local.txt", "unexpected history");
    let local = p.repo.commit("fixture: unexpected local commit");
    p.tick();
    assert_eq!(p.repo.head(), local);
    assert_ne!(local, delivered);
    assert_eq!(p.repo.git(["rev-parse", "origin/main"]), delivered);
    let log = std::fs::read_to_string(p.env.log_dir().join("tick.log")).unwrap();
    let lines = log
        .lines()
        .filter(|l| l.contains("event=canonical_checkout_sync_failed"))
        .map(|l| {
            l.split_once(' ')
                .unwrap()
                .1
                .replace(p.repo.path().to_str().unwrap(), "[PROJECT]")
        })
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!("diverged-main-sync-refused", lines);
}

fn observation_only() -> Tracked {
    let project = Tracked::integrating();
    let mut config: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&project.repo.read("instrukt.yaml")).unwrap();
    config["modules"]["todos"] = false.into();
    project
        .repo
        .write("instrukt.yaml", &serde_yaml_ng::to_string(&config).unwrap());
    project
        .repo
        .commit("configure observation without work dispatch");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    documented::sync(&project.env, &project.repo);
    let head = project.repo.git(["rev-parse", "HEAD"]);
    project.github.set_branch(REPOSITORY, "main", &head);
    project
        .github
        .set_status(REPOSITORY, &head, "ci", StatusState::Success);
    project.github.clear_requests();
    project
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG1
#[test]
fn failed_app_issuance_never_attempts_anonymous_ci_observation() {
    let project = observation_only();
    // Every machine secret goes but the event transport's key.
    let secrets = project.env.instrukt_home().join("secrets.env");
    let kept: String = std::fs::read_to_string(&secrets)
        .unwrap()
        .lines()
        .filter(|line| line.starts_with("INSTRUKT_NATS_SEED="))
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&secrets, kept).unwrap();
    project.tick().success();
    assert!(project.github.requests().is_empty());
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG1
#[test]
fn app_issuance_retry_deadlines_defer_credentials_and_ci_requests_across_ticks() {
    let mut project = observation_only();
    let until: jiff::Timestamp = "2030-01-01T00:05:00Z".parse().unwrap();
    project
        .github
        .rate_limit_next(1, until.as_second().try_into().unwrap());
    project.tick_at("2030-01-01T00:00:00Z").success();
    assert_eq!(project.github.requests_to("GET", "/status").len(), 0);
    assert_eq!(project.github.requests_to("GET", "/check-runs").len(), 0);
    project.github.clear_requests();
    project.tick_at("2030-01-01T00:01:00Z").success();
    assert!(project.github.requests().is_empty());
    project.tick_at("2030-01-01T00:05:01Z").success();
    assert_eq!(project.github.requests_to("GET", "/status").len(), 1);
    assert_eq!(project.github.requests_to("GET", "/check-runs").len(), 1);
}

// spec: project/instrukt/spec/feature/runner/event-activation UC-EA2
#[test]
fn failed_dependency_checks_reach_the_integrator_once_with_their_exact_evidence() {
    let project = Tracked::integrating();
    let branch = "renovate/graphifyy-0.x";
    let updater = project
        .env
        .clone_repo(&project.env.path("demo-origin.git"), "updater");
    updater.git(["checkout", "-b", branch]);
    updater.write("dependency.txt", "updated dependency\n");
    let head = updater.commit("build: update a pinned dependency");
    updater.git(["push", "--quiet", "origin", branch]);
    project.github.set_check_run(
        REPOSITORY,
        &head,
        "pinned Graphify contract",
        CheckRun::InProgress,
    );
    project.tick();
    assert_eq!(project.rt.started_count(), 0);
    project.github.set_check_run(
        REPOSITORY,
        &head,
        "pinned Graphify contract",
        CheckRun::Completed(Conclusion::Success),
    );
    project.tick();
    assert_eq!(project.rt.started_count(), 0);
    project.github.set_check_run(
        REPOSITORY,
        &head,
        "pinned Graphify contract",
        CheckRun::Completed(Conclusion::Failure),
    );
    project.tick();
    assert_eq!(project.rt.started_count(), 1);
    log_snapshot!(
        "dependency-failure",
        project.rt.opening("s1").replace(&head, "<dependency head>")
    );
    project.rt.set_status("s1", "ended ok");
    project.tick();
    assert_eq!(project.rt.sent_count("s1"), 0);
    // A failed rerun is new evidence even at the same commit. Bug deduplication
    // belongs to the integrator, not a delivery gate that would hide that run.
    project.github.set_check_run(
        REPOSITORY,
        &head,
        "pinned Graphify contract",
        CheckRun::Completed(Conclusion::Failure),
    );
    project.tick();
    assert_eq!(project.rt.sent_count("s1"), 1);
}

// spec: project/instrukt/spec/feature/runner/event-activation UC-EA2
#[test]
fn dependency_observation_uses_project_prefixes_and_ignores_other_or_disabled_branches() {
    let project = Tracked::integrating();
    let updater = project
        .env
        .clone_repo(&project.env.path("demo-origin.git"), "custom-updater");
    updater.write("dependency.txt", "updated dependency\n");
    let head = updater.commit("build: update dependency");
    for branch in ["feature/unrelated", "deps/libraries"] {
        updater.git([
            "push",
            "--quiet",
            "origin",
            &format!("HEAD:refs/heads/{branch}"),
        ]);
    }
    project.github.set_check_run(
        REPOSITORY,
        &head,
        "required test",
        CheckRun::Completed(Conclusion::Failure),
    );
    project.tick();
    assert_eq!(project.rt.started_count(), 0);
    let config = project.repo.read("instrukt.yaml");
    project.repo.write(
        "instrukt.yaml",
        &format!("{config}\nci: {{dependency_branch_prefixes: ['deps/']}}\n"),
    );
    project.tick();
    assert_eq!(project.rt.started_count(), 1);
    project.rt.set_status("s1", "ended ok");
    project.repo.write(
        "instrukt.yaml",
        &format!("{config}\nci: {{dependency_branch_prefixes: []}}\n"),
    );
    project.github.set_check_run(
        REPOSITORY,
        &head,
        "another required test",
        CheckRun::Completed(Conclusion::Failure),
    );
    project.tick();
    assert_eq!(project.rt.sent_count("s1"), 0);
}

// spec: project/instrukt/spec/feature/runner/event-activation UC-EA2
#[test]
fn a_required_dependency_check_on_a_later_github_page_reaches_the_integrator() {
    let project = Tracked::integrating();
    let updater = project
        .env
        .clone_repo(&project.env.path("demo-origin.git"), "paged-updater");
    updater.write("dependency.txt", "updated dependency\n");
    let head = updater.commit("build: update dependency");
    updater.git([
        "push",
        "--quiet",
        "origin",
        "HEAD:refs/heads/renovate/paged",
    ]);
    let successful: Vec<_> = (1..=30).map(|id| serde_json::json!({"id": id, "name": format!("successful-{id}"), "status": "completed", "conclusion": "success"})).collect();
    for (suffix, checks) in [
        (format!("/commits/{head}/check-runs"), successful),
        (
            format!("/commits/{head}/check-runs?page=2"),
            vec![
                serde_json::json!({"id": 901, "name": "required contract", "status": "completed", "conclusion": "failure"}),
            ],
        ),
    ] {
        project.github.respond_once(
            "GET",
            &suffix,
            common::github::CannedResponse {
                status: 200,
                body: serde_json::json!({"total_count": 31, "check_runs": checks}),
                headers: Vec::new(),
            },
        );
    }
    project.tick();
    assert_eq!(project.rt.started_count(), 1);
    log_snapshot!(
        "paged-dependency-failure",
        project.rt.opening("s1").replace(&head, "<dependency head>")
    );
}

/// How many `name` events the log holds whose envelope names `commit`.
fn logged(project: &crate::fixtures::reviewed::Reviewed, name: &str, commit: &str) -> usize {
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    db.query_row(
        "SELECT count(*) FROM events WHERE name = ?1 AND instr(envelope, ?2) > 0",
        [name, commit],
        |row| row.get::<_, usize>(0),
    )
    .unwrap()
}

/// `instrukt repo commit` with the routing option `routing` of everything
/// staged in `dir`, as session `session`; returns the commit's id.
fn commit_as(
    project: &crate::fixtures::reviewed::Reviewed,
    dir: &std::path::Path,
    session: &str,
    routing: &[&str],
    message: &str,
) -> String {
    let out = project
        .env
        .instrukt(dir)
        .env("T3CODE_THREAD_ID", session)
        .args(["repo", "commit", "--message", message])
        .args(routing)
        .assert()
        .success();
    String::from_utf8(out.get_output().stdout.clone())
        .unwrap()
        .trim()
        .to_owned()
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG7
#[test]
fn a_developers_agent_decides_whether_its_commit_owes_review() {
    use crate::fixtures::reviewed::{REPOSITORY, Reviewed};
    const BASIS: &str = "fixes a typo in the readme; no behaviour changes";
    let project = Reviewed::opted_in();

    // The agent judges its one-off change to owe no review and says why
    // when committing.
    let adhoc = project.env.path("adhoc");
    project.repo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        "ad-hoc",
        adhoc.to_str().unwrap(),
        "main",
    ]);
    std::fs::write(adhoc.join("README.md"), "# demo, without the typo\n").unwrap();
    project.env.git(&adhoc, ["add", "--all"]);
    let oneoff = commit_as(
        &project,
        &adhoc,
        "oneoff-author",
        &["--exempt", BASIS],
        "docs: fix a typo in the readme",
    );
    let shown = project
        .as_session("anyone")
        .args(["review", "show", &oneoff])
        .assert()
        .success();
    log_snapshot!(
        "uc-ig7-exemption-shown",
        String::from_utf8(shown.get_output().stdout.clone()).unwrap()
    );

    // Every other commit integrated with it is covered: an approved head
    // and the integrator's merges, which git reproduces.
    let feature = project.push("feature", "feature.txt");
    project
        .record("feature-reviewer", &feature, "approve")
        .success();
    project
        .repo
        .git(["checkout", "--quiet", "-b", "integrate", "main"]);
    project.repo.git([
        "merge",
        "--quiet",
        "--no-ff",
        "-m",
        "merge feature",
        "feature",
    ]);
    project.repo.git([
        "merge",
        "--quiet",
        "--no-ff",
        "-m",
        "merge ad-hoc",
        "ad-hoc",
    ]);
    let candidate = project.repo.head();
    project.repo.git(["push", "--quiet", "origin", "integrate"]);
    project.repo.git(["checkout", "--quiet", "main"]);
    project
        .github
        .set_branch(REPOSITORY, "integrate", &candidate);
    project.tick();
    assert_eq!(
        logged(&project, "runner.review_needed", &candidate),
        0,
        "the change is integrated without a review being started for it"
    );
    let shown = project
        .as_session("anyone")
        .args(["review", "show", &candidate])
        .assert()
        .success();
    // The derived approval names the one-off commit's exemption among its
    // covering items.
    log_snapshot!(
        "uc-ig7-derived-approval",
        String::from_utf8(shown.get_output().stdout.clone())
            .unwrap()
            .replace(&oneoff, "<one-off commit>")
    );

    // A further commit reaches integration with neither a review nor a
    // declared decision, from a session the runtime holds.
    project.rt.open_session("author-a");
    let work = project.env.path("author-work");
    project.repo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        "author-work",
        work.to_str().unwrap(),
        &candidate,
    ]);
    std::fs::write(work.join("parser.rs"), "fn parse() {}\n").unwrap();
    project.env.git(&work, ["add", "--all"]);
    let undecided = commit_as(
        &project,
        &work,
        "author-a",
        &["--review"],
        "feat: parse the input",
    );
    project.env.git(
        &work,
        ["push", "--quiet", "origin", "author-work:integrate"],
    );
    project
        .github
        .set_branch(REPOSITORY, "integrate", &undecided);
    let started = project.rt.started_count();
    project.tick();
    project.tick();
    // The authoring agent is asked to decide, once over both wake-ups.
    log_snapshot!(
        "uc-ig7-author-ask",
        project
            .rt
            .input_log("author-a")
            .replace(&undecided, "<undecided commit>")
    );
    assert_eq!(
        logged(&project, "runner.candidate_held", &undecided),
        1,
        "the integrator is told once that the candidate is held"
    );
    assert_eq!(
        (
            logged(&project, "runner.review_needed", &undecided),
            project.rt.started_count()
        ),
        (0, started),
        "no review of it starts while the agent has not asked for one"
    );

    // Once the author delegates an independent commit-reviewer sub-thread, that
    // reviewer records its approving verdict via `instrukt review record`,
    // settling the candidate without automatic runner dispatch.
    project
        .record("reviewer-child", &undecided, "approve")
        .success();
    project.tick();
    let settled = project
        .as_session("anyone")
        .args(["review", "show", &undecided])
        .assert()
        .success();
    let base = project.repo.git(["merge-base", &undecided, "main"]);
    log_snapshot!(
        "uc-ig7-delegated-verdict",
        String::from_utf8(settled.get_output().stdout.clone())
            .unwrap()
            .replace(&base, "<pinned base>")
    );
    assert_eq!(
        (
            logged(&project, "runner.review_needed", &undecided),
            project.rt.started_count()
        ),
        (0, started),
        "no automatic review starts once the delegated reviewer settles the candidate"
    );
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG8
#[test]
fn a_revised_review_keeps_a_commit_off_canonical_main_even_after_green_ci_until_a_later_head_is_approved()
 {
    let project = finalized(true);
    let c1 = project.repo.git(["rev-parse", "origin/tidy-imports/work"]);

    // Integrator composes c1 into origin/integrate and CI reports green
    // (note `review.automatic` is false on Tracked::integrating()).
    project.repo.git([
        "push",
        "--quiet",
        "origin",
        &format!("{c1}:refs/heads/integrate"),
    ]);
    project.github.set_branch(REPOSITORY, "integrate", &c1);
    project
        .github
        .set_status(REPOSITORY, &c1, "ci", StatusState::Success);
    project.tick();

    let events_of = |name: &str| -> Vec<serde_json::Value> {
        let db = project
            .env
            .instrukt_home()
            .join("state")
            .join("instrukt.db");
        let conn = instrukt_core::state_db::rusqlite::Connection::open(db).unwrap();
        let mut stmt = conn
            .prepare("SELECT payload FROM events WHERE name = ?1 ORDER BY seq ASC")
            .unwrap();
        stmt.query_map([name], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|raw| serde_json::from_str(&raw.unwrap()).unwrap())
            .collect()
    };
    assert!(
        events_of("runner.ci_completed")
            .iter()
            .any(|e| e["candidate"] == c1 && e["result"] == "success"),
        "before revision, green CI reports candidate complete"
    );

    // Co-review revises c1's build verdict to changes_requested (post-attempt `--commit`).
    project
        .env
        .instrukt(project.repo.path())
        .env("T3CODE_THREAD_ID", "s2")
        .args([
            "todo",
            "artifacts",
            "write",
            "tidy-imports",
            "review-findings",
            "Revised findings: confirmed defect in import sorting.",
        ])
        .assert()
        .success();
    project
        .env
        .instrukt(project.repo.path())
        .env("T3CODE_THREAD_ID", "s2")
        .args([
            "todo",
            "stamp",
            "tidy-imports",
            "--verdict",
            "changes_requested",
            "--phase",
            "build_review",
            "--commit",
            &c1,
        ])
        .assert()
        .success();

    project.tick();
    let held_events = events_of("runner.candidate_held");
    assert!(
        held_events.iter().any(|e| {
            e["candidate"] == c1
                && e["gate_holds"].as_array().is_some_and(|holds| {
                    holds
                        .iter()
                        .any(|h| h["commit"] == c1 && h["cause"] == "revised_changes_requested")
                })
        }),
        "integrator must be told the candidate is held for revised_changes_requested: {held_events:?}"
    );
    assert!(
        events_of("runner.ci_completed")
            .iter()
            .any(|e| e["candidate"] == c1 && e["result"] == "failure"),
        "revised change request must fail the candidate even after earlier green CI and with review.automatic off"
    );

    // Push a later fix commit c2 containing c1, approve c2 strictly after the
    // revision, compose c2 into origin/integrate, and mark CI green.
    let fix_wt = project.env.home().join("fix-wt");
    project.repo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        "tidy-imports/fix",
        fix_wt.to_str().unwrap(),
        &c1,
    ]);
    std::fs::write(fix_wt.join("src/lib.rs"), "// sorted cleanly\n").unwrap();
    project.env.git(&fix_wt, ["add", "src/lib.rs"]);
    project.env.git(
        &fix_wt,
        ["commit", "--quiet", "-m", "fix: address revised review"],
    );
    let c2 = project.env.git(&fix_wt, ["rev-parse", "HEAD"]);
    project.env.git(
        &fix_wt,
        ["push", "--quiet", "origin", "HEAD:tidy-imports/work"],
    );
    project
        .env
        .git(&fix_wt, ["push", "--quiet", "origin", "HEAD:integrate"]);
    project.repo.git(["fetch", "--quiet", "origin"]);
    project.github.set_branch(REPOSITORY, "integrate", &c2);
    project
        .github
        .set_status(REPOSITORY, &c2, "ci", StatusState::Success);

    // Record independent approval on c2 strictly after the revision.
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(5);
    let base = project.repo.git(["merge-base", &c2, "main"]);
    project
        .env
        .instrukt(project.repo.path())
        .env("T3CODE_THREAD_ID", "s2")
        .env("INSTRUKT_NOW", later.to_string())
        .args([
            "review",
            "record",
            "--head",
            &c2,
            "--base",
            &base,
            "--verdict",
            "approve",
            "--report",
            "-",
        ])
        .write_stdin("# Follow-up review\n\nFix verified; approving.\n")
        .assert()
        .success();

    project
        .env
        .instrukt(project.env.home())
        .env(
            "INSTRUKT_NOW",
            (later + jiff::SignedDuration::from_secs(10)).to_string(),
        )
        .arg("tick")
        .assert()
        .success();
    assert!(
        !events_of("runner.candidate_held")
            .iter()
            .any(|e| e["candidate"] == c2),
        "a candidate containing a later head approved after the revision is no longer held"
    );
    assert!(
        events_of("runner.ci_completed")
            .iter()
            .any(|e| e["candidate"] == c2 && e["result"] == "success"),
        "released candidate completes green"
    );
}
