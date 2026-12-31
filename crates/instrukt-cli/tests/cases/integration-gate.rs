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

/// The integrator's session on a [`finalized`] project, started after the
/// finalizer's and the reviewer's.
const INTEGRATOR: &str = "s3";

/// The project's canonical head reports green CI.
fn with_ci(project: &Tracked) {
    project
        .github
        .set_status(REPOSITORY, &project.repo.head(), "ci", StatusState::Success)
        .unwrap();
}

/// A project whose developer finalized `tidy-imports` on its work branch;
/// no wake-up has seen it yet.
fn finalized() -> Tracked {
    let project = Tracked::integrating();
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
    project
}

/// The integrator, started by the first wake-up, has finished its turn.
fn integrator_parks(project: &Tracked) {
    assert_eq!(
        project.rt.started_count(),
        3,
        "the finalizer, reviewer and integrator started"
    );
    project.rt.set_status(INTEGRATOR, "ended ok");
}

/// A project with CI on its canonical head and a candidate on `integrate`
/// that no todo delivered; returns the candidate too.
fn proposed() -> (Tracked, String) {
    let project = Tracked::integrating();
    with_ci(&project);
    project.repo.git(["checkout", "--quiet", "-b", "candidate"]);
    project.repo.write("candidate.txt", "a candidate\n");
    let candidate = project.repo.commit("feat: a candidate");
    project.repo.git(["checkout", "--quiet", "main"]);
    push_candidate(&project, &candidate);
    (project, candidate)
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

/// The events `message` hands over: each one's name and data.
fn delivered_events(message: &str) -> Vec<(String, serde_json::Value)> {
    message
        .lines()
        .filter(|line| line.starts_with('{'))
        .map(|line| {
            let mut event: serde_json::Value = serde_json::from_str(line).unwrap();
            let name = event["type"].as_str().unwrap().to_owned();
            (name, event["data"].take())
        })
        .collect()
}

/// The work branch's head.
fn work_head(project: &Tracked) -> String {
    project.repo.git(["rev-parse", "tidy-imports/work"])
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG1
#[test]
fn finalized_work_and_its_candidates_wake_the_integrator_with_exact_results() {
    let mut project = finalized();
    project.tick();
    log_snapshot!(
        "integrator-started-for-finalized-work",
        work::redact(&project.rt.opening(INTEGRATOR))
    );
    integrator_parks(&project);

    // The project has no CI yet.
    let unchecked = work_head(&project);
    push_candidate(&project, &unchecked);
    project.tick();
    assert_eq!(project.rt.sent_count(INTEGRATOR), 1);
    log_snapshot!(
        "no-ci",
        project
            .rt
            .sent(INTEGRATOR, 1)
            .replace(&unchecked, "<candidate>")
    );
    project.rt.set_status(INTEGRATOR, "ended ok");

    // It gains CI, and the next candidate fails there.
    with_ci(&project);
    let path = project.env.path("native-tidy-imports");
    let candidate = |content: &str, message: &str| {
        std::fs::write(path.join("src/lib.rs"), content).unwrap();
        project.env.git(&path, ["add", "src/lib.rs"]);
        project.env.git(&path, ["commit", "--quiet", "-m", message]);
        let commit = project.env.git(&path, ["rev-parse", "HEAD"]);
        push_candidate(&project, &commit);
        commit
    };
    let failed = candidate("// sorted, broken\n", "refactor: sort the rest");
    project
        .github
        .set_check_run(
            REPOSITORY,
            &failed,
            "test",
            CheckRun::Completed(Conclusion::Failure),
        )
        .unwrap();
    project.tick();
    assert_eq!(project.rt.sent_count(INTEGRATOR), 2);
    project.rt.set_status(INTEGRATOR, "ended ok");

    // The integrator makes a trivial fix and pushes the repaired candidate;
    // the failed one keeps its red result.
    let repaired = candidate("// sorted, fixed\n", "fix: keep the module compiling");
    project
        .github
        .set_check_run(REPOSITORY, &repaired, "test", CheckRun::InProgress)
        .unwrap();
    project.tick();
    assert_eq!(
        project.rt.sent_count(INTEGRATOR),
        2,
        "the repaired candidate's CI is still running"
    );

    project
        .github
        .set_check_run(
            REPOSITORY,
            &repaired,
            "test",
            CheckRun::Completed(Conclusion::Success),
        )
        .unwrap();
    let sweep = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(31);
    project.tick_at(&sweep.to_string()).success();

    assert_eq!(project.rt.sent_count(INTEGRATOR), 3);
    assert_eq!(project.rt.started_count(), 3);
    log_snapshot!(
        "red-then-repaired",
        format!(
            "{}\n---\n{}",
            project.rt.sent(INTEGRATOR, 2),
            project.rt.sent(INTEGRATOR, 3)
        )
        .replace(&failed, "<failed candidate>")
        .replace(&repaired, "<repaired candidate>")
    );
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG2
#[test]
fn a_revert_is_woken_with_its_own_result_never_the_reverted_deliverys() {
    let mut project = Tracked::integrating();
    project.repo.write("delivery.txt", "a failing delivery\n");
    let delivered = project.repo.commit("feat: a failing delivery");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    project
        .github
        .set_status(REPOSITORY, &delivered, "ci", StatusState::Failure)
        .unwrap();
    project.tick();
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(
        delivered_events(&project.rt.opening("s1")),
        [(
            "runner.main_failing".to_owned(),
            serde_json::json!({"project": "demo", "head": delivered})
        )]
    );
    project.rt.set_status("s1", "ended ok");

    // The integrator pushes a revert of the delivery for integration.
    project
        .repo
        .git(["checkout", "--quiet", "-b", "revert-delivery"]);
    project.repo.git(["revert", "--no-edit", &delivered]);
    let revert = project.repo.head();
    project.repo.git(["checkout", "--quiet", "main"]);
    push_candidate(&project, &revert);
    project.tick();
    assert_eq!(
        project.rt.sent_count("s1"),
        0,
        "the revert's CI is still running"
    );

    project
        .github
        .set_check_run(
            REPOSITORY,
            &revert,
            "test",
            CheckRun::Completed(Conclusion::Success),
        )
        .unwrap();
    let sweep = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(31);
    project.tick_at(&sweep.to_string()).success();

    assert_eq!(project.rt.sent_count("s1"), 1);
    log_snapshot!(
        "revert-candidate",
        project
            .rt
            .sent("s1", 1)
            .replace(&revert, "<revert>")
            .replace(&delivered, "<reverted delivery>")
    );
}

/// A published canonical checkout and its local bare remote, without workflow
/// or GitHub fixtures: this journey receives an already integrated commit.
fn published_checkout() -> (common::TestEnv, common::Repo) {
    let env = common::TestEnv::new();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_instrukt"),
        env.path("runtime-bin/instrukt"),
    )
    .unwrap();
    let repo = documented::project(
        &env,
        "demo",
        &[(
            "docs/project/concept/baseline.md",
            documented::snippet(
                "concept",
                "Baseline",
                "Previous contract.",
                "",
                &[],
                "Before.\n",
            ),
        )],
    );
    env.run(repo.path(), ["hooks", "install"]).success();
    documented::sync(&env, &repo);
    if !repo.git(["status", "--porcelain"]).is_empty() {
        repo.commit("fixture: include generated publication files");
    }
    let origin = env.bare_remote("demo-origin");
    repo.git(["remote", "add", "origin", origin.to_str().unwrap()]);
    repo.git(["push", "--quiet", "-u", "origin", "main"]);
    (env, repo)
}

fn sync_refusals(env: &common::TestEnv, repo: &common::Repo) -> String {
    std::fs::read_to_string(env.log_dir().join("tick.log"))
        .unwrap()
        .lines()
        .filter(|line| {
            line.split_whitespace()
                .any(|field| field == "event=canonical_checkout_sync_failed")
        })
        .map(|l| {
            l.split_once(' ')
                .unwrap()
                .1
                .replace(repo.path().to_str().unwrap(), "[PROJECT]")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG4
#[test]
fn a_tick_preserves_dirty_work_then_publishes_integrated_contracts_on_retry() {
    use instrukt_core::{home::Home, ids::ProjectSlug, publication::PublishedRecord};
    use std::time::Duration;
    let (env, repo) = published_checkout();
    let old = repo.head();
    let other = env.clone_repo(&env.path("demo-origin.git"), "integrator");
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
    let home = Home::at_user_home(env.home().to_path_buf());
    let slug = ProjectSlug::parse("demo").unwrap();

    repo.write("uncommitted.txt", "owned by another session");
    repo.git(["add", "uncommitted.txt"]);
    env.run(env.home(), ["tick"]).success();
    assert_eq!(repo.head(), old);
    assert_eq!(
        std::fs::read(repo.path().join("uncommitted.txt")).unwrap(),
        b"owned by another session"
    );
    assert_eq!(
        PublishedRecord::load(&home, &slug)
            .unwrap()
            .unwrap()
            .commit
            .as_str(),
        old
    );
    insta::assert_snapshot!("dirty-main-sync-refused", sync_refusals(&env, &repo));

    repo.git(["rm", "-f", "uncommitted.txt"]);
    env.run(env.home(), ["tick"]).success();
    assert_eq!(repo.head(), delivered);
    crate::common::wait_until("post-merge publication", Duration::from_secs(30), || {
        !PublishedRecord::load(&home, &slug)
            .unwrap()
            .is_none_or(|r| r.commit.as_str() != delivered)
    });
    let out = env
        .run(
            repo.path(),
            ["docs", "get", "project/demo/concept/remote-contract"],
        )
        .success();
    insta::assert_snapshot!(
        "contracts-from-other-computer",
        crate::common::delivered_text(&env.normalized_stdout(&out))
    );
}

#[test]
fn a_tick_preserves_diverged_local_history_instead_of_forcing_main() {
    let (env, repo) = published_checkout();
    let other = env.clone_repo(&env.path("demo-origin.git"), "integrator");
    other.write("remote.txt", "green");
    let delivered = other.commit("integrator: promote candidate");
    other.git(["push", "--quiet", "origin", "main"]);
    repo.write("local.txt", "unexpected history");
    let local = repo.commit("fixture: unexpected local commit");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(repo.head(), local);
    assert_ne!(local, delivered);
    assert_eq!(repo.git(["rev-parse", "origin/main"]), delivered);
    insta::assert_snapshot!("diverged-main-sync-refused", sync_refusals(&env, &repo));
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
    project
        .github
        .set_branch(REPOSITORY, "main", &head)
        .unwrap();
    project
        .github
        .set_status(REPOSITORY, &head, "ci", StatusState::Success)
        .unwrap();
    project.github.clear_requests().unwrap();
    project
}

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
    assert!(project.github.requests().unwrap().is_empty());
}

#[test]
fn app_issuance_rate_limit_refuses_anonymous_ci_reads_and_resumes_when_clear() {
    let mut project = observation_only();
    let until: jiff::Timestamp = "2030-01-01T00:05:00Z".parse().unwrap();
    project
        .github
        .rate_limit_next(1, until.as_second().try_into().unwrap())
        .unwrap();
    project.tick_at("2030-01-01T00:00:00Z").success();
    let observations = |project: &Tracked| {
        project
            .github
            .requests()
            .unwrap()
            .into_iter()
            .filter(|req| {
                req.method == "GET"
                    && matches!(
                        req.path.split('/').collect::<Vec<_>>().as_slice(),
                        ["", "repos", _, _, "commits", _, "status" | "check-runs"]
                    )
            })
            .map(|req| req.path)
            .collect::<Vec<_>>()
    };
    assert!(observations(&project).is_empty());
    project.github.clear_requests().unwrap();
    // Source pacing lives in the runner process's outside gate rather than in
    // `state/instrukt.db`, so a subsequent `tick` process resumes observation
    // once GitHub stops rate-limiting token issuance.
    project.tick_at("2030-01-01T00:05:01Z").success();
    let head = project.repo.head();
    let mut reads = observations(&project);
    reads.sort();
    assert_eq!(
        reads,
        ["check-runs", "status"]
            .map(|endpoint| format!("/repos/{REPOSITORY}/commits/{head}/{endpoint}"))
    );
}

// spec: project/instrukt/spec/feature/runner/event-activation UC-EA2
#[test]
fn failed_dependency_checks_reach_the_integrator_once_with_their_exact_evidence() {
    let project = Tracked::integrating();
    let config = project.repo.read("instrukt.yaml");
    project.repo.write(
        "instrukt.yaml",
        &format!("{config}\nci: {{dependency_branch_prefixes: ['deps/']}}\n"),
    );
    project
        .repo
        .commit("config: declare dependency branch prefix");
    let updater = project
        .env
        .clone_repo(&project.env.path("demo-origin.git"), "updater");
    let branch = "deps/libraries";
    let failed = || CheckRun::Completed(Conclusion::Failure);
    // Pushes a new commit as `on`'s head; a check run and a commit status
    // fail on it.
    let updates = std::cell::Cell::new(0);
    let push = |on: &str| {
        updates.set(updates.get() + 1);
        updater.git(["checkout", "--quiet", "--detach", "origin/main"]);
        updater.write("dependency.txt", &format!("update {}\n", updates.get()));
        let head = updater.commit(&format!("build: update {on}"));
        updater.git([
            "push",
            "--quiet",
            "--force",
            "origin",
            &format!("HEAD:refs/heads/{on}"),
        ]);
        project
            .github
            .set_branch(REPOSITORY, on, &head)
            .unwrap()
            .set_check_run(REPOSITORY, &head, "required test", failed())
            .unwrap()
            .set_status(
                REPOSITORY,
                &head,
                "renovate/artifacts",
                StatusState::Failure,
            )
            .unwrap();
        head
    };
    push("feature/unrelated");
    push("deps/draft");
    project
        .github
        .seed_pull(
            REPOSITORY,
            common::github::PullSeed {
                title: "build: a draft update".into(),
                head: "deps/draft".into(),
                base: "main".into(),
                draft: true,
                login: Some("renovate[bot]".into()),
                association: Some("NONE".into()),
                fork: None,
            },
        )
        .unwrap();
    // The one event `message` carries, about `head`; returns the failed
    // check run's identity.
    let failing = |message: &str, head: &str| -> u64 {
        let events = delivered_events(message);
        let [(name, data)] = events.as_slice() else {
            panic!("one event: {events:?}");
        };
        assert_eq!(name, "runner.dependency_update_waiting");
        let run = data["failed"][0]["id"].as_u64().unwrap();
        let status = data["failed"][1]["id"].as_u64().unwrap();
        assert_eq!(
            data,
            &serde_json::json!({
                "project": "demo",
                "branch": branch,
                "head": head,
                "pull_request": null,
                "reason": "failing",
                "failed": [
                    {"kind": "check_run", "id": run, "name": "required test", "conclusion": "failure"},
                    {"kind": "status", "id": status, "name": "renovate/artifacts", "conclusion": "failure"},
                ],
            })
        );
        run
    };

    // While another check still runs, the failure waits for it.
    let head = push(branch);
    let slow = |run: CheckRun| {
        project
            .github
            .set_check_run(REPOSITORY, &head, "slow shard", run)
            .unwrap();
    };
    slow(CheckRun::InProgress);
    project.tick_sweep();
    assert_eq!(project.rt.started_count(), 0);

    slow(CheckRun::Completed(Conclusion::Success));
    project.tick_sweep();
    assert_eq!(project.rt.started_count(), 1);
    let opening = project.rt.opening("s1");
    let destination: Vec<_> = opening
        .lines()
        .filter(|line| {
            line.starts_with("Procedure:") || line.starts_with("Role:") || line.starts_with("Home:")
        })
        .collect();
    insta::assert_snapshot!(destination.join("\n"), @r"
    Procedure: acme/procedure/integrate
    Role: integrator
    Home: project:demo
    ");
    let first_run = failing(&opening, &head);

    // Observing the same failed run again delivers nothing.
    project.rt.set_status("s1", "ended ok");
    project.tick_sweep();
    assert_eq!(project.rt.sent_count("s1"), 0);

    // A failed rerun on the unchanged head is fresh evidence.
    project
        .github
        .set_check_run(REPOSITORY, &head, "required test", failed())
        .unwrap();
    project.tick_sweep();
    assert_eq!(project.rt.sent_count("s1"), 1);
    assert_ne!(failing(&project.rt.sent("s1", 1), &head), first_run);

    // The integrator works: a failing head waits, and the next one on the
    // branch takes its place.
    project.rt.set_status("s1", "running");
    push(branch);
    project.tick_sweep();
    assert_eq!(project.rt.sent_count("s1"), 1);
    let newest = push(branch);
    project.tick_sweep();
    assert_eq!(project.rt.sent_count("s1"), 1);
    project.rt.set_status("s1", "ended ok");
    project.tick_sweep();
    assert_eq!(project.rt.sent_count("s1"), 2);
    failing(&project.rt.sent("s1", 2), &newest);
    assert_eq!(project.rt.started_count(), 1);
}

// spec: project/instrukt/spec/feature/runner/event-activation UC-EA8
#[test]
fn held_and_stalled_dependency_pull_requests_wake_integrator_without_disturbing_automerge() {
    let mut project = Tracked::integrating();
    project
        .github
        .serve_branches_from(REPOSITORY, &project.env.path("demo-origin.git"))
        .unwrap();
    let updater = project
        .env
        .clone_repo(&project.env.path("demo-origin.git"), "updater");

    // 1. Label arrives BEFORE CI turns green (`renovate/alpha-2.x`).
    updater.write("alpha.txt", "v2\n");
    let alpha_head = updater.commit("build(deps): update alpha to v2");
    updater.git([
        "push",
        "--quiet",
        "origin",
        "HEAD:refs/heads/renovate/alpha-2.x",
    ]);
    let pr_alpha = project
        .github
        .seed_pull(
            REPOSITORY,
            common::github::PullSeed {
                title: "chore(deps): update alpha to v2".into(),
                head: "renovate/alpha-2.x".into(),
                base: "main".into(),
                draft: false,
                login: Some("renovate[bot]".into()),
                association: Some("NONE".into()),
                fork: None,
            },
        )
        .unwrap();
    project
        .github
        .edit_issue(REPOSITORY, pr_alpha, |view| {
            view.labels.push("needs-agent".into());
        })
        .unwrap();
    project
        .github
        .set_check_run(REPOSITORY, &alpha_head, "ci", CheckRun::InProgress)
        .unwrap();

    // 2. Unlabelled green PR (`renovate/beta-1.x`): stays untouched while young,
    //    then gets `needs-agent` label AFTER CI is already green.
    updater.git(["checkout", "--quiet", "main"]);
    updater.write("beta.txt", "v1.2\n");
    let beta_head = updater.commit("build(deps): update beta to v1.2");
    updater.git([
        "push",
        "--quiet",
        "origin",
        "HEAD:refs/heads/renovate/beta-1.x",
    ]);
    let pr_beta = project
        .github
        .seed_pull(
            REPOSITORY,
            common::github::PullSeed {
                title: "chore(deps): update beta to v1.2".into(),
                head: "renovate/beta-1.x".into(),
                base: "main".into(),
                draft: false,
                login: Some("renovate[bot]".into()),
                association: Some("NONE".into()),
                fork: None,
            },
        )
        .unwrap();
    project
        .github
        .set_check_run(
            REPOSITORY,
            &beta_head,
            "ci",
            CheckRun::Completed(Conclusion::Success),
        )
        .unwrap();

    // 3. Draft PR with `needs-agent` and green CI: ignored.
    updater.git(["checkout", "--quiet", "main"]);
    updater.write("draft.txt", "v3\n");
    let draft_head = updater.commit("build(deps): draft update");
    updater.git([
        "push",
        "--quiet",
        "origin",
        "HEAD:refs/heads/renovate/draft-3.x",
    ]);
    let pr_draft = project
        .github
        .seed_pull(
            REPOSITORY,
            common::github::PullSeed {
                title: "chore(deps): draft update".into(),
                head: "renovate/draft-3.x".into(),
                base: "main".into(),
                draft: true,
                login: Some("renovate[bot]".into()),
                association: Some("NONE".into()),
                fork: None,
            },
        )
        .unwrap();
    project
        .github
        .edit_issue(REPOSITORY, pr_draft, |view| {
            view.labels.push("needs-agent".into());
        })
        .unwrap();
    project
        .github
        .set_check_run(
            REPOSITORY,
            &draft_head,
            "ci",
            CheckRun::Completed(Conclusion::Success),
        )
        .unwrap();

    // 4. Unlabelled PR (`renovate/gamma-1.x`): green and young -> no event;
    //    at 7+ days sweep -> emits `stalled` once even after rebase.
    updater.git(["checkout", "--quiet", "main"]);
    updater.write("gamma.txt", "v1.1\n");
    let gamma_head = updater.commit("build(deps): update gamma");
    updater.git([
        "push",
        "--quiet",
        "origin",
        "HEAD:refs/heads/renovate/gamma-1.x",
    ]);
    let pr_gamma = project
        .github
        .seed_pull(
            REPOSITORY,
            common::github::PullSeed {
                title: "chore(deps): update gamma".into(),
                head: "renovate/gamma-1.x".into(),
                base: "main".into(),
                draft: false,
                login: Some("renovate[bot]".into()),
                association: Some("NONE".into()),
                fork: None,
            },
        )
        .unwrap();
    project
        .github
        .set_check_run(
            REPOSITORY,
            &gamma_head,
            "ci",
            CheckRun::Completed(Conclusion::Success),
        )
        .unwrap();

    // 12 hours after creation: alpha is pending, beta/gamma are unlabelled
    // green, draft is draft -> zero wakes.
    project.tick_at("2026-01-01T12:00:00Z").success();
    assert_eq!(project.rt.started_count(), 0);

    // Idle tick 1 minute later (no sweep, no notices, unchanged heads) makes
    // zero GitHub calls.
    let before_idle = project.github.requests().unwrap().len();
    project.tick_at("2026-01-01T12:01:00Z").success();
    assert_eq!(project.github.requests().unwrap().len(), before_idle);
    assert_eq!(project.rt.started_count(), 0);

    // Alpha's CI turns green after its label; beta gets its label after its
    // CI. Both are held.
    project
        .github
        .set_check_run(
            REPOSITORY,
            &alpha_head,
            "ci",
            CheckRun::Completed(Conclusion::Success),
        )
        .unwrap();
    project
        .github
        .edit_issue(REPOSITORY, pr_beta, |view| {
            view.labels.push("needs-agent".into());
        })
        .unwrap();
    project.tick_at("2026-01-01T12:35:00Z").success();
    assert_eq!(project.rt.started_count(), 1);
    let waiting = |branch: &str, head: &str, pull: u64, reason: &str| {
        (
            "runner.dependency_update_waiting".to_owned(),
            serde_json::json!({
                "project": "demo",
                "branch": branch,
                "head": head,
                "pull_request": pull,
                "reason": reason,
                "failed": [],
            }),
        )
    };
    let mut held = delivered_events(&project.rt.opening("s1"));
    held.sort_by_key(|(_, data)| data["branch"].to_string());
    assert_eq!(
        held,
        [
            waiting("renovate/alpha-2.x", &alpha_head, pr_alpha, "held"),
            waiting("renovate/beta-1.x", &beta_head, pr_beta, "held"),
        ]
    );
    project.rt.set_status("s1", "ended ok");

    // After 7 days at sweep, unlabelled gamma emits `stalled` once.
    project.tick_at("2026-01-08T01:00:00Z").success();
    assert_eq!(project.rt.sent_count("s1"), 1);
    assert_eq!(
        delivered_events(&project.rt.sent("s1", 1)),
        [waiting(
            "renovate/gamma-1.x",
            &gamma_head,
            pr_gamma,
            "stalled"
        )]
    );
    project.rt.set_status("s1", "ended ok");

    // Rebasing gamma to a new head does not re-emit `stalled` for the same PR.
    updater.git(["checkout", "--quiet", "renovate/gamma-1.x"]);
    updater.write("gamma.txt", "v1.1 rebased\n");
    let gamma_rebased = updater.commit("build(deps): rebase gamma");
    updater.git([
        "push",
        "--quiet",
        "--force",
        "origin",
        "HEAD:refs/heads/renovate/gamma-1.x",
    ]);
    project
        .github
        .set_check_run(
            REPOSITORY,
            &gamma_rebased,
            "ci",
            CheckRun::Completed(Conclusion::Success),
        )
        .unwrap();
    project.tick_at("2026-01-08T02:00:00Z").success();
    assert_eq!(project.rt.sent_count("s1"), 1);

    // An unauthorized 403 on `/pulls` does not block `failing` CI detection.
    updater.git(["checkout", "--quiet", "main"]);
    updater.write("delta.txt", "v4\n");
    let delta_head = updater.commit("build(deps): update delta");
    updater.git([
        "push",
        "--quiet",
        "origin",
        "HEAD:refs/heads/renovate/delta-4.x",
    ]);
    project
        .github
        .set_check_run(
            REPOSITORY,
            &delta_head,
            "ci",
            CheckRun::Completed(Conclusion::Failure),
        )
        .unwrap();
    project
        .github
        .respond_once(
            "GET",
            "/pulls",
            common::github::CannedResponse {
                status: 403,
                body: serde_json::json!({"message": "Resource not accessible by integration"}),
                headers: Vec::new(),
            },
        )
        .unwrap();
    project.tick_at("2026-01-08T03:00:00Z").success();
    assert_eq!(project.rt.sent_count("s1"), 2);
    let events = delivered_events(&project.rt.sent("s1", 2));
    let run = events[0].1["failed"][0]["id"].clone();
    assert!(run.is_u64());
    assert_eq!(
        events,
        [(
            "runner.dependency_update_waiting".to_owned(),
            serde_json::json!({
                "project": "demo",
                "branch": "renovate/delta-4.x",
                "head": delta_head,
                "pull_request": null,
                "reason": "failing",
                "failed": [
                    {"kind": "check_run", "id": run, "name": "ci", "conclusion": "failure"},
                ],
            })
        )]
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
        .set_branch(REPOSITORY, "integrate", &candidate)
        .unwrap();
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
        .set_branch(REPOSITORY, "integrate", &undecided)
        .unwrap();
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
    let project = finalized();
    with_ci(&project);
    let c1 = project.repo.git(["rev-parse", "origin/tidy-imports/work"]);

    // Integrator composes c1 into origin/integrate and CI reports green
    // (note `review.automatic` is false on Tracked::integrating()).
    project.repo.git([
        "push",
        "--quiet",
        "origin",
        &format!("{c1}:refs/heads/integrate"),
    ]);
    project
        .github
        .set_branch(REPOSITORY, "integrate", &c1)
        .unwrap();
    project
        .github
        .set_status(REPOSITORY, &c1, "ci", StatusState::Success)
        .unwrap();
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
    project
        .github
        .set_branch(REPOSITORY, "integrate", &c2)
        .unwrap();
    project
        .github
        .set_status(REPOSITORY, &c2, "ci", StatusState::Success)
        .unwrap();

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

#[test]
fn owner_approval_re_wakes_integrator_when_holding_occurred_after_green_ci() {
    use instrukt_runner::events::{CiResult, Event, GateHoldCause};

    let mut project = finalized();
    with_ci(&project);
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner1", "admin")
        .unwrap();
    let main_head = project.repo.git(["rev-parse", "main"]);
    let c1 = project.repo.git(["rev-parse", "origin/tidy-imports/work"]);
    project
        .github
        .set_branch(REPOSITORY, "main", &main_head)
        .unwrap();
    project
        .github
        .set_branch(REPOSITORY, "tidy-imports/work", &c1)
        .unwrap();

    let db_path = project
        .env
        .instrukt_home()
        .join("state")
        .join("instrukt.db");
    let events_of = |name: &str| -> Vec<(String, serde_json::Value)> {
        let conn = instrukt_core::state_db::rusqlite::Connection::open(&db_path).unwrap();
        let mut stmt = conn
            .prepare("SELECT id, payload FROM events WHERE name = ?1 ORDER BY seq ASC")
            .unwrap();
        stmt.query_map([name], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .map(|row| {
            let (id, raw) = row.unwrap();
            (id, serde_json::from_str(&raw).unwrap())
        })
        .collect()
    };

    // 1. Integrator pushes c1 to `integrate`, CI reports green, tick reflects PR and emits first `ci_completed`.
    push_candidate(&project, &c1);
    project
        .github
        .set_branch(REPOSITORY, "integrate", &c1)
        .unwrap();
    project
        .github
        .set_status(REPOSITORY, &c1, "ci", StatusState::Success)
        .unwrap();
    let t1 = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(1);
    project.tick_at(&t1.to_string()).success();
    let pull_number: u64 = {
        let conn = instrukt_core::state_db::rusqlite::Connection::open(&db_path).unwrap();
        conn.query_row(
            "SELECT r.pull_number FROM reflections r JOIN todos t ON t.id = r.todo_id WHERE t.slug = 'tidy-imports'",
            [],
            |row| row.get(0),
        )
        .unwrap()
    };
    let initial_ci = events_of(Event::CI_COMPLETED);
    assert_eq!(initial_ci.len(), 1);
    assert_eq!(initial_ci[0].1["candidate"], c1);
    assert_eq!(initial_ci[0].1["result"], CiResult::Success.as_str());
    project.rt.consume(INTEGRATOR);
    integrator_parks(&project);

    // 2. Owner1 posts a COMMENTED review on the todo PR -> `candidate_held {owner_gate}`.
    project
        .github
        .seed_review(
            REPOSITORY,
            pull_number,
            "owner1",
            "COMMENTED",
            "Hold on, checking one import-order detail.",
        )
        .unwrap();
    let t2 = t1 + jiff::SignedDuration::from_mins(31);
    project.tick_at(&t2.to_string()).success();
    // Reflection inbound (`dispatch_project`) and `EventWake` run concurrently in
    // one tick; a second tick guarantees `EventWake` observes `review_gates`
    // regardless of thread scheduling order.
    let t2b = t2 + jiff::SignedDuration::from_mins(1);
    project.tick_at(&t2b.to_string()).success();
    let held = events_of(Event::CANDIDATE_HELD);
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].1["candidate"], c1);
    assert!(held[0].1["gate_holds"].as_array().is_some_and(|holds| {
        holds.iter().any(|h| {
            h["commit"] == c1
                && h["cause"] == GateHoldCause::OwnerGate.as_str()
                && h["pull_request"] == pull_number
        })
    }));
    assert_eq!(events_of(Event::CI_COMPLETED).len(), 1);
    project.rt.consume(INTEGRATOR);
    project.rt.set_status(INTEGRATOR, "ended ok");
    let sends_before_release = project.rt.sent_count(INTEGRATOR);

    // 3. Owner1 posts an APPROVED review -> releases owner gate and re-wakes integrator with c1 success.
    project
        .github
        .seed_review(
            REPOSITORY,
            pull_number,
            "owner1",
            "APPROVED",
            "Looks good to ship.",
        )
        .unwrap();
    let t3 = t2b + jiff::SignedDuration::from_mins(31);
    project.tick_at(&t3.to_string()).success();
    let t3b = t3 + jiff::SignedDuration::from_mins(1);
    project.tick_at(&t3b.to_string()).success();
    let after_release = events_of(Event::CI_COMPLETED);
    assert_eq!(
        after_release.len(),
        2,
        "releasing owner_gate after an earlier green report must emit a fresh ci_completed: {after_release:?}"
    );
    assert_ne!(after_release[0].0, after_release[1].0);
    assert_eq!(after_release[1].1["candidate"], c1);
    assert_eq!(after_release[1].1["result"], CiResult::Success.as_str());
    assert_eq!(
        project.rt.sent_count(INTEGRATOR),
        sends_before_release + 1,
        "integrator must be woken with c1's now-complete result on owner-gate release"
    );
    log_snapshot!(
        "owner-gate-release-after-green-ci",
        project
            .rt
            .sent(INTEGRATOR, sends_before_release + 1)
            .replace(&c1, "<candidate>")
    );
}

// spec: project/instrukt/spec/feature/workflow/integration-gate UC-IG9
#[test]
fn unrelated_passes_do_not_complete_a_candidate_missing_required_checks() {
    use instrukt_runner::events::{CiResult, Event};

    let (mut project, candidate) = proposed();
    let main_head = project.repo.head();
    for unrelated in ["CodeQL", "Analyze (rust)"] {
        project
            .github
            .set_check_run(
                REPOSITORY,
                &candidate,
                unrelated,
                CheckRun::Completed(Conclusion::Success),
            )
            .unwrap();
    }
    let require_checks = || {
        let policy = common::github::CannedResponse {
            status: 200,
            body: serde_json::json!({
                "name": "main",
                "commit": {"sha": main_head},
                "protected": true,
                "protection": {
                    "enabled": true,
                    "required_status_checks": {
                        "enforcement_level": "everyone",
                        "contexts": ["ci/required-test", "ci/required-lint"],
                        "checks": [
                            {"context": "ci/required-test", "app_id": null},
                            {"context": "ci/required-lint", "app_id": null},
                        ],
                    }
                }
            }),
            headers: Vec::new(),
        };
        project
            .github
            .respond_once("GET", "/branches/main", policy)
            .unwrap();
    };

    require_checks();
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        0,
        "unrelated passing checks must not wake the integrator while required checks are missing"
    );

    // Once the required checks pass too, the same candidate completes.
    for required in ["ci/required-test", "ci/required-lint"] {
        project
            .github
            .set_check_run(
                REPOSITORY,
                &candidate,
                required,
                CheckRun::Completed(Conclusion::Success),
            )
            .unwrap();
    }
    require_checks();
    let sweep = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(31);
    project.tick_at(&sweep.to_string()).success();
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(
        delivered_events(&project.rt.opening("s1")),
        [(
            Event::CI_COMPLETED.to_owned(),
            serde_json::json!({
                "project": "demo",
                "candidate": candidate,
                "result": CiResult::Success.as_str(),
            })
        )]
    );
}

#[test]
fn an_unreadable_policy_completes_no_candidate_and_hides_no_red_main() {
    use instrukt_runner::events::Event;

    let (mut project, candidate) = proposed();
    let main_head = project.repo.head();
    let rules = |status: u16, body: serde_json::Value| {
        project
            .github
            .respond_once(
                "GET",
                "/rules/branches/main",
                common::github::CannedResponse {
                    status,
                    body,
                    headers: Vec::new(),
                },
            )
            .unwrap();
    };
    let gate = |state: StatusState| {
        project
            .github
            .set_status(REPOSITORY, &candidate, "ci/gate", state)
            .unwrap();
    };

    // The policy read first would let the candidate complete once its one
    // required check passes.
    rules(
        200,
        serde_json::json!([{
            "type": "required_status_checks",
            "parameters": {
                "required_status_checks": [{"context": "ci/gate", "integration_id": null}]
            }
        }]),
    );
    gate(StatusState::Pending);
    project.tick();
    assert_eq!(project.rt.started_count(), 0);

    // The check passes and the canonical head fails while the policy cannot
    // be read.
    gate(StatusState::Success);
    project
        .github
        .set_status(REPOSITORY, &main_head, "ci", StatusState::Failure)
        .unwrap();
    rules(500, serde_json::json!({"message": "Internal Server Error"}));
    let sweep = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(31);
    project.tick_at(&sweep.to_string()).success();
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(
        delivered_events(&project.rt.opening("s1")),
        [(
            Event::MAIN_FAILING.to_owned(),
            serde_json::json!({"project": "demo", "head": main_head})
        )]
    );
    project.rt.set_status("s1", "ended ok");

    // A wake that asks GitHub nothing does not fall back on the policy read
    // before.
    let idle = sweep + jiff::SignedDuration::from_mins(1);
    project.tick_at(&idle.to_string()).success();
    assert_eq!(project.rt.sent_count("s1"), 0);
}

#[test]
fn admitted_reviewer_delegates_review_requirement_while_preserving_review_gate() {
    use crate::fixtures::reviewed::{REPOSITORY as REVIEW_REPO, REVIEWER_APP, Reviewed};
    use instrukt_runner::events::Event;

    let project = Reviewed::opted_in();
    let candidate = project.push("integrate", "reviewed.txt");
    project
        .github
        .set_check_run(
            REVIEW_REPO,
            &candidate,
            "ci/unit",
            CheckRun::Completed(Conclusion::Success),
        )
        .unwrap();

    let rules = || common::github::CannedResponse {
        status: 200,
        body: serde_json::json!([{
            "type": "required_status_checks",
            "parameters": {
                "required_status_checks": [
                    {"context": "ci/unit", "integration_id": null},
                    {"context": "instrukt/review", "integration_id": REVIEWER_APP},
                ]
            }
        }]),
        headers: Vec::new(),
    };

    // Before review approval, the independent review gate holds the candidate
    // even though `ci/unit` passed and `instrukt/review` is delegated.
    project
        .github
        .respond_once("GET", "/rules/branches/main", rules())
        .unwrap();
    project.tick();
    assert_eq!(
        logged(&project, Event::CI_COMPLETED, &candidate),
        0,
        "admitted reviewer path must keep candidate pending until review approves"
    );

    // Once an independent reviewer approves, the next tick publishes the
    // `instrukt/review = success` status, and the following sweep observes it
    // so the delegated requirement + green CI completes the candidate.
    project
        .record("independent-reviewer", &candidate, "approve")
        .success();
    project
        .github
        .respond_once("GET", "/rules/branches/main", rules())
        .unwrap();
    let publish_tick = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(1);
    project
        .env
        .instrukt(project.env.home())
        .env("INSTRUKT_NOW", publish_tick.to_string())
        .arg("tick")
        .assert()
        .success();
    assert!(
        project
            .github
            .statuses(REVIEW_REPO, &candidate)
            .unwrap()
            .iter()
            .any(|s| s["context"] == "instrukt/review" && s["state"] == "success"),
        "reviewer bot must publish approving instrukt/review status"
    );
    project
        .github
        .respond_once("GET", "/rules/branches/main", rules())
        .unwrap();
    let observe_tick = publish_tick + jiff::SignedDuration::from_mins(31);
    project
        .env
        .instrukt(project.env.home())
        .env("INSTRUKT_NOW", observe_tick.to_string())
        .arg("tick")
        .assert()
        .success();
    assert_eq!(
        logged(&project, Event::CI_COMPLETED, &candidate),
        1,
        "approved candidate with delegated review requirement and green CI must complete"
    );
}
