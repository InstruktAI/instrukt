//! `project/instrukt/spec/feature/runner/worktree-reclamation`: instrukt
//! reclaims the regenerable output todo worktrees hold, itself.
#![allow(clippy::unwrap_used, reason = "isolated CLI setup")]
use std::path::{Path, PathBuf};

use crate::fixtures::workflow::Crew;
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_core::state_db::rusqlite::Connection;

const BUILD: &str = "crew/procedure/build";

/// The crew's project, as published on this computer, declaring as
/// regenerable `build/out` and `latest`, which it ignores; `out`, which it
/// ignores but in which it tracks a file; `vendored`, which it tracks; and
/// `gen`, which it neither tracks nor ignores. It also ignores `target` and
/// `cache` without declaring them.
fn declaring() -> Crew {
    let crew = Crew::new();
    let repo = &crew.project.repo;
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nboard: acme/1\nmodules:\n  todos: true\ngithub:\n  repository: {}\nworkflow:\n  domain: crew\nregenerable:\n  - build/out\n  - out\n  - gen\n  - vendored\n  - latest\n",
            crate::fixtures::work::REPOSITORY
        ),
    );
    repo.write(".gitignore", "/build\n/out\n/latest\n/target\n/cache\n");
    repo.write("vendored/lib.txt", "vendored source");
    repo.write("out/keep.txt", "tracked inside ignored output");
    repo.git(["add", "--force", "out/keep.txt"]);
    repo.commit("declare the regenerable output");
    repo.git(["push", "--quiet", "origin", "main"]);
    crew.project.env.run(crew.root(), ["sync"]).success();
    crew
}

/// The staging locations left beside `worktree`.
fn staged_beside(worktree: &Path) -> Vec<String> {
    std::fs::read_dir(worktree.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".instrukt-rg-"))
        .collect()
}

/// A todo `slug` whose plan is approved and whose worktree its own
/// orchestrator session entered.
fn prepared(crew: &mut Crew, slug: &str) {
    crew.project
        .env
        .set_env("T3CODE_THREAD_ID", &format!("lead-{slug}"));
    crew.project.create(slug, "change", "Keep list depth.");
    crew.write(slug, "implementation-plan", "Track depth.");
    crew.write(slug, "plan-review-findings", "No findings.");
    crew.stamp(slug, &["--verdict", "approve", "--phase", "plan_review"]);
    crew.next("work", slug);
}

/// A role attempt of `slug` dispatched into its worktree under `procedure`,
/// bound to a session named for the todo: its session and worktree.
fn attempt(crew: &Crew, slug: &str, role: &str, procedure: &str) -> (String, PathBuf) {
    crew.next("work", slug);
    let out = crew
        .project
        .env
        .instrukt(crew.root())
        .args([
            "todo", "attempt", slug, "--role", role, "--brief", "-", "--json",
        ])
        .args(["--procedure", procedure, "--args", slug])
        .write_stdin("Do the assigned role.")
        .assert()
        .success();
    let value: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let id = format!("{slug}-{role}-{}", value["attempt"].as_u64().unwrap());
    crew.runtime.open_session(&id);
    let worktree = PathBuf::from(value["worktree"].as_str().unwrap());
    crew.project
        .env
        .instrukt(crew.root())
        .args(["todo", "bind", slug, "--role", role])
        .args(["--attempt", &value["attempt"].to_string()])
        .args(["--session", &format!("t3:{id}")])
        .args(["--worktree", worktree.to_str().unwrap()])
        .args(["--branch", value["branch"].as_str().unwrap()])
        .args(["--base", value["base"].as_str().unwrap()])
        .assert()
        .success();
    (format!("t3:{id}"), worktree)
}

/// `todo stamp <slug> <args>` as the session `session`, in `worktree`.
fn stamp_as(crew: &Crew, session: &str, worktree: &Path, slug: &str, args: &[&str]) {
    crew.project
        .env
        .instrukt(worktree)
        .env("T3CODE_THREAD_ID", session.strip_prefix("t3:").unwrap())
        .args(["todo", "stamp", slug])
        .args(args)
        .assert()
        .success();
}

/// A built worktree of `slug`: a commit on its work branch, published, and
/// build output under `target`.
fn built(crew: &Crew, session: &str, worktree: &Path, slug: &str) {
    std::fs::write(worktree.join("work.txt"), slug).unwrap();
    crew.project.env.git(worktree, ["add", "work.txt"]);
    crew.project
        .env
        .git(worktree, ["commit", "--quiet", "-m", "role work"]);
    crew.project.env.git(
        worktree,
        ["push", "--quiet", "origin", &format!("HEAD:{slug}/work")],
    );
    crew.project.repo.git(["fetch", "--quiet", "origin"]);
    stamp_as(crew, session, worktree, slug, &["--build-started"]);
    output(worktree);
}

/// Build output under the worktree's declared `build/out` and its
/// undeclared `target`.
fn output(worktree: &Path) {
    std::fs::create_dir_all(worktree.join("build/out")).unwrap();
    std::fs::write(worktree.join("build/out/app"), "binary").unwrap();
    std::fs::create_dir_all(worktree.join("target/debug")).unwrap();
    std::fs::write(worktree.join("target/debug/app"), "binary").unwrap();
}

/// What git says of `worktree`: its commit, branch and status.
fn git_state(crew: &Crew, worktree: &Path) -> (String, String, String) {
    let git = |args: &[&str]| crew.project.env.git(worktree, args);
    (
        git(&["rev-parse", "HEAD"]),
        git(&["branch", "--show-current"]),
        git(&["status", "--porcelain", "--untracked-files=all"]),
    )
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR1
#[test]
fn the_runner_reclaims_declared_output_from_an_idle_worktree_only() {
    let mut crew = declaring();

    // Idle: its candidate is handed to integration.
    prepared(&mut crew, "handed");
    let (builder, handed) = attempt(&crew, "handed", "builder", BUILD);
    built(&crew, &builder, &handed, "handed");
    stamp_as(&crew, &builder, &handed, "handed", &["--build-complete"]);
    let (reviewer, _) = attempt(
        &crew,
        "handed",
        "build-reviewer",
        "crew/procedure/review-build",
    );
    crew.write("handed", "review-findings", "Approve the exact candidate.");
    stamp_as(
        &crew,
        &reviewer,
        &handed,
        "handed",
        &["--verdict", "approve", "--phase", "build_review"],
    );
    let (finalizer, _) = attempt(&crew, "handed", "finalizer", "crew/procedure/finalize");
    stamp_as(&crew, &finalizer, &handed, "handed", &["--role-complete"]);
    crew.tier_0_skip("handed");
    stamp_as(&crew, &finalizer, &handed, "handed", &["--finalize-ready"]);

    // Between its rounds: built, its review not yet started.
    prepared(&mut crew, "between");
    let (builder, between) = attempt(&crew, "between", "builder", BUILD);
    built(&crew, &builder, &between, "between");
    stamp_as(&crew, &builder, &between, "between", &["--build-complete"]);

    // Held, with a role attempt still open in its worktree.
    prepared(&mut crew, "working");
    let (builder, working) = attempt(&crew, "working", "builder", BUILD);
    built(&crew, &builder, &working, "working");
    crew.todo([
        "update",
        "working",
        "--hold",
        "--reason",
        "waiting on a decision",
        "--needs-human",
        "true",
    ]);

    let before = git_state(&crew, &handed);
    let threads = crew.runtime.thread_calls();
    crew.project.env.run(crew.root(), ["tick"]).success();

    assert!(!handed.join("build/out").exists());
    assert!(staged_beside(&handed).is_empty());
    assert_eq!(git_state(&crew, &handed), before);
    assert!(handed.join("target/debug/app").is_file());
    assert!(handed.join("out/keep.txt").is_file());
    assert!(between.join("build/out/app").is_file());
    assert!(working.join("build/out/app").is_file());
    assert_eq!(crew.runtime.thread_calls(), threads);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR14
#[test]
fn a_request_clarified_during_a_build_leaves_the_worktree_its_output() {
    let mut crew = declaring();
    prepared(&mut crew, "clarified");
    // The session holding the todo builds itself: no role attempt is open.
    let worktree = crew.workspace("clarified");
    crew.todo_in(&worktree, ["stamp", "clarified", "--build-started"]);
    output(&worktree);

    crew.write("clarified", "input", "Keep nested list depth.");
    crew.project.env.run(crew.root(), ["tick"]).success();

    assert!(worktree.join("build/out/app").is_file());
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR2
#[test]
fn a_working_session_reclaims_only_its_own_worktrees_declared_output() {
    let mut crew = declaring();
    prepared(&mut crew, "own");
    let (builder, own) = attempt(&crew, "own", "builder", BUILD);
    output(&own);
    std::fs::create_dir_all(own.join("cache")).unwrap();
    std::fs::write(own.join("cache/kept"), "undeclared").unwrap();
    std::fs::create_dir_all(own.join("gen")).unwrap();
    std::fs::write(own.join("gen/new.txt"), "untracked work").unwrap();
    // An absolute referent, which still resolves once the link is staged.
    std::os::unix::fs::symlink(own.join("target"), own.join("latest")).unwrap();
    prepared(&mut crew, "other");
    let (_, other) = attempt(&crew, "other", "builder", BUILD);
    output(&other);
    let before = git_state(&crew, &own);
    let reclaim = |session: &str| {
        crew.project
            .env
            .instrukt(&crew.project.env.path(""))
            .env("T3CODE_THREAD_ID", session)
            .args(["repo", "reclaim"])
            .assert()
    };

    let reclaimed = reclaim(builder.strip_prefix("t3:").unwrap()).success();
    insta::assert_snapshot!(
        String::from_utf8_lossy(&reclaimed.get_output().stdout),
        @r"
    removed: build/out
    removed: latest
    left: out (git does not ignore it)
    left: gen (git does not ignore it)
    left: vendored (git does not ignore it)
    "
    );
    assert!(!own.join("build/out").exists());
    assert!(std::fs::symlink_metadata(own.join("latest")).is_err());
    assert!(staged_beside(&own).is_empty());
    assert_eq!(git_state(&crew, &own), before);
    assert!(own.join("target/debug/app").is_file());
    assert!(own.join("out/keep.txt").is_file());
    assert!(own.join("gen/new.txt").is_file());
    assert!(own.join("vendored/lib.txt").is_file());
    assert!(own.join("cache/kept").is_file());
    assert!(other.join("build/out/app").is_file());

    let refused = reclaim("unbound").failure();
    insta::assert_snapshot!(
        String::from_utf8_lossy(&refused.get_output().stderr),
        @"instrukt: no todo assignment binds this caller to a worktree; the todo attempt its dispatcher reserved would, once bound to this session in that attempt's worktree (`instrukt todo bind <slug> --role <role> --attempt <attempt> --session <session> --worktree <worktree> --branch <branch> --base <base>`, with the worktree, branch and base the reservation names)"
    );
}

/// Counts active rows in `worktree_submissions` for `project` and `worktree`.
fn submission_count(env: &crate::common::TestEnv, project: &str, worktree: &Path) -> i64 {
    let canonical = instrukt_core::git::canonical_path(worktree);
    let db = Connection::open(env.instrukt_home().join("state/instrukt.db")).unwrap();
    db.query_row(
        "SELECT COUNT(*) FROM worktree_submissions WHERE project = ?1 AND worktree = ?2",
        instrukt_core::state_db::rusqlite::params![project, canonical.to_string_lossy().as_ref()],
        |row| row.get(0),
    )
    .unwrap()
}

/// Sets up an isolated project with `todos: false` (and runner events active via
/// `runner.runtime`), a bare `origin` remote, a running NATS server, and `FakeT3`.
fn ad_hoc_project(
    regenerable: bool,
) -> (
    crate::common::TestEnv,
    crate::common::Repo,
    PathBuf,
    crate::fixtures::t3::FakeT3,
    crate::common::nats::NatsServer,
) {
    let env = crate::common::TestEnv::new();
    let nats = crate::common::nats::NatsServer::new();
    let t3 = crate::fixtures::t3::FakeT3::create(&env);
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    let nats_yaml = nats.declaration(&env, None);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner:\n  runtime: t3\n{nats_yaml}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
        ),
    )
    .unwrap();
    let origin = env.path("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    env.git(&origin, ["init", "--bare", "--initial-branch=main"]);
    let repo = env.git_repo("demo");
    let regen_yaml = if regenerable {
        "regenerable:\n  - build/out\n  - out\n  - gen\n  - vendored\n"
    } else {
        ""
    };
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: false\n{regen_yaml}"
        ),
    );
    repo.write(".gitignore", "/build\n/out\n/target\n");
    repo.write("vendored/lib.txt", "vendored source");
    repo.write("out/keep.txt", "tracked inside ignored output");
    repo.git(["add", "--force", "out/keep.txt"]);
    repo.commit("initial project");
    repo.git(["remote", "add", "origin", origin.to_str().unwrap()]);
    repo.git(["push", "--quiet", "-u", "origin", "main"]);
    repo.git(["fetch", "--quiet", "origin"]);
    t3.add_project(repo.path());
    env.run(repo.path(), ["sync"]).success();
    env.run(repo.path(), ["tick"]).success();
    (env, repo, origin, t3, nats)
}

/// Adds a linked worktree on `branch` with one commit `msg`, optionally pushing it.
fn add_ad_hoc_worktree(
    env: &crate::common::TestEnv,
    repo: &crate::common::Repo,
    name: &str,
    branch: &str,
    push: bool,
) -> PathBuf {
    let wt = env.path(&format!("wt-{name}"));
    repo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        branch,
        wt.to_str().unwrap(),
        "origin/main",
    ]);
    std::fs::write(wt.join(format!("{name}.txt")), format!("work {name}\n")).unwrap();
    env.git(&wt, ["add", &format!("{name}.txt")]);
    env.git(&wt, ["commit", "--quiet", "-m", &format!("work {name}")]);
    if push {
        env.git(&wt, ["push", "--quiet", "-u", "origin", branch]);
        repo.git(["fetch", "--quiet", "origin"]);
    }
    wt
}

fn ad_hoc_staged_beside(worktree: &Path) -> Vec<String> {
    std::fs::read_dir(worktree.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".instrukt-arg-") || name.starts_with(".instrukt-ar-"))
        .collect()
}

fn git_state_at(env: &crate::common::TestEnv, worktree: &Path) -> (String, String, String) {
    (
        env.git(worktree, ["rev-parse", "HEAD"]),
        env.git(worktree, ["branch", "--show-current"]),
        env.git(worktree, ["status", "--porcelain", "--untracked-files=all"]),
    )
}

fn session_launches(t3: &crate::fixtures::t3::FakeT3) -> Vec<String> {
    t3.calls()
        .into_iter()
        .filter(|c| c.starts_with("thread start") || c.starts_with("thread send"))
        .collect()
}

fn seed_worktree_session(
    t3: &crate::fixtures::t3::FakeT3,
    repo: &Path,
    id: &str,
    status: &str,
    worktree: &Path,
) {
    t3.seed(id, repo, id, "work");
    t3.set_status(id, status);
    t3.change(id, "worktreePath", serde_json::json!(worktree));
}

fn submit_worktree(env: &crate::common::TestEnv, worktree: &Path, session: Option<&str>) {
    let mut cmd = env.instrukt(worktree);
    match session {
        Some(id) => {
            cmd.env("T3CODE_THREAD_ID", id);
        }
        None => {
            cmd.env_remove("T3CODE_THREAD_ID");
        }
    }
    cmd.args(["repo", "submit"]).assert().success();
}

fn merge_to_origin_main(repo: &crate::common::Repo, branch: &str) {
    repo.git([
        "merge",
        "--quiet",
        "--no-ff",
        "-m",
        &format!("merge {branch}"),
        branch,
    ]);
    repo.git(["push", "--quiet", "origin", "main"]);
    repo.git(["fetch", "--quiet", "origin"]);
}

fn has_branch(repo_path: &Path, branch: &str) -> bool {
    instrukt_core::git::ref_tip(repo_path, &format!("refs/heads/{branch}"))
        .unwrap()
        .is_some()
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR3
#[test]
fn waiting_submitted_ad_hoc_worktree_reclaims_declared_output() {
    let (env, repo, _origin, t3, _nats) = ad_hoc_project(true);
    let wt = add_ad_hoc_worktree(&env, &repo, "idle", "adhoc/idle", false);
    output(&wt);
    seed_worktree_session(&t3, repo.path(), "adhoc-idle", "idle", &wt);
    submit_worktree(&env, &wt, Some("adhoc-idle"));

    let before = git_state_at(&env, &wt);
    let launches_before = session_launches(&t3);

    env.run(repo.path(), ["tick"]).success();

    assert!(!wt.join("build/out").exists());
    assert!(ad_hoc_staged_beside(&wt).is_empty());
    assert_eq!(git_state_at(&env, &wt), before);
    assert!(wt.join("target/debug/app").is_file());
    assert!(wt.join("out/keep.txt").is_file());
    assert!(wt.join("vendored/lib.txt").is_file());
    assert_eq!(submission_count(&env, "demo", &wt), 1);
    assert_eq!(session_launches(&t3), launches_before);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR5
#[test]
fn waiting_submitted_ad_hoc_worktree_with_uncommitted_changes_keeps_output() {
    let (env, repo, _origin, t3, _nats) = ad_hoc_project(true);
    let wt = add_ad_hoc_worktree(&env, &repo, "dirty", "adhoc/dirty", false);
    output(&wt);
    submit_worktree(&env, &wt, None);
    // Representative row of UC-WR5 Scenario Outline (uncommitted changes); head/branch
    // movement guards are covered by colocated pure unit tests in reclamation/_ad_hoc.rs.
    std::fs::write(wt.join("uncommitted.txt"), "dirty\n").unwrap();

    let launches_before = session_launches(&t3);
    env.run(repo.path(), ["tick"]).success();

    assert!(wt.join("build/out/app").is_file());
    assert_eq!(session_launches(&t3), launches_before);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR6
#[test]
fn waiting_submitted_ad_hoc_worktree_with_active_turn_keeps_output() {
    let (env, repo, _origin, t3, _nats) = ad_hoc_project(true);
    let wt = add_ad_hoc_worktree(&env, &repo, "active", "adhoc/active", false);
    output(&wt);
    seed_worktree_session(&t3, repo.path(), "adhoc-active", "running", &wt);
    submit_worktree(&env, &wt, Some("adhoc-active"));

    let launches_before = session_launches(&t3);
    env.run(repo.path(), ["tick"]).success();

    assert!(wt.join("build/out/app").is_file());
    assert_eq!(session_launches(&t3), launches_before);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR7
#[test]
fn waiting_submitted_ad_hoc_worktree_fails_safe_during_runtime_outage_then_reclaims() {
    let (env, repo, _origin, t3, _nats) = ad_hoc_project(true);
    let wt = add_ad_hoc_worktree(&env, &repo, "unobs", "adhoc/unobs", false);
    output(&wt);
    seed_worktree_session(&t3, repo.path(), "adhoc-unobs", "idle", &wt);
    submit_worktree(&env, &wt, Some("adhoc-unobs"));

    let launches_before = session_launches(&t3);
    t3.flag("family-failure", true);
    env.run(repo.path(), ["tick"]).success();
    assert!(wt.join("build/out/app").is_file());

    t3.flag("family-failure", false);
    env.run(repo.path(), ["tick"]).success();
    assert!(!wt.join("build/out").exists());
    assert_eq!(session_launches(&t3), launches_before);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR4
#[test]
fn merged_submitted_ad_hoc_worktree_and_branches_are_removed_mechanically() {
    let (env, repo, origin, t3, _nats) = ad_hoc_project(false);
    let wt = add_ad_hoc_worktree(&env, &repo, "merged", "adhoc/merged", true);
    submit_worktree(&env, &wt, None);
    merge_to_origin_main(&repo, "adhoc/merged");

    let launches_before = session_launches(&t3);
    env.run(repo.path(), ["tick"]).success();

    assert!(!wt.exists());
    assert!(!has_branch(repo.path(), "adhoc/merged"));
    assert!(!has_branch(&origin, "adhoc/merged"));
    assert_eq!(submission_count(&env, "demo", &wt), 0);
    assert_eq!(session_launches(&t3), launches_before);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR8
#[test]
fn held_merged_ad_hoc_worktree_gates_branch_deletion_until_hold_clears() {
    let (env, repo, origin, t3, _nats) = ad_hoc_project(false);
    let wt = add_ad_hoc_worktree(&env, &repo, "held", "adhoc/held", true);
    submit_worktree(&env, &wt, None);
    merge_to_origin_main(&repo, "adhoc/held");
    // Representative row of UC-WR8 Scenario Outline (uncommitted changes); lock, active,
    // and unobservable hold branches are covered by colocated unit tests in _ad_hoc.rs.
    std::fs::write(wt.join("uncommitted.txt"), "unsaved\n").unwrap();

    let launches_before = session_launches(&t3);
    env.run(repo.path(), ["tick"]).success();

    assert!(wt.exists());
    assert!(has_branch(repo.path(), "adhoc/held"));
    assert!(has_branch(&origin, "adhoc/held"));
    assert_eq!(submission_count(&env, "demo", &wt), 1);

    std::fs::remove_file(wt.join("uncommitted.txt")).unwrap();
    env.run(repo.path(), ["tick"]).success();

    assert!(!wt.exists());
    assert!(!has_branch(repo.path(), "adhoc/held"));
    assert!(!has_branch(&origin, "adhoc/held"));
    assert_eq!(submission_count(&env, "demo", &wt), 0);
    assert_eq!(session_launches(&t3), launches_before);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR9
#[test]
fn merged_ad_hoc_worktree_switched_to_another_branch_stays_while_branch_cleans_up() {
    let (env, repo, origin, _t3, _nats) = ad_hoc_project(false);
    let wt = add_ad_hoc_worktree(&env, &repo, "switched", "adhoc/switched", true);
    submit_worktree(&env, &wt, None);
    merge_to_origin_main(&repo, "adhoc/switched");
    // Representative row of UC-WR9 Scenario Outline (switched to another branch);
    // detached-head departure is covered by colocated pure unit tests in _ad_hoc.rs.
    env.git(&wt, ["checkout", "--quiet", "-b", "adhoc/switched-away"]);

    env.run(repo.path(), ["tick"]).success();

    assert!(wt.exists());
    assert!(!has_branch(repo.path(), "adhoc/switched"));
    assert!(!has_branch(&origin, "adhoc/switched"));
    assert_eq!(submission_count(&env, "demo", &wt), 0);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR10
#[test]
fn merged_submitted_branch_with_newer_local_commits_preserves_local_and_origin_branches() {
    let (env, repo, origin, _t3, _nats) = ad_hoc_project(false);
    let wt = add_ad_hoc_worktree(&env, &repo, "moved", "adhoc/moved", true);
    submit_worktree(&env, &wt, None);
    merge_to_origin_main(&repo, "adhoc/moved");
    // Representative row of UC-WR10 Scenario Outline (newer local commits); checked-out-elsewhere
    // branch guard is covered by colocated pure unit tests in reclamation/_ad_hoc.rs.
    std::fs::write(wt.join("extra.txt"), "extra\n").unwrap();
    env.git(&wt, ["add", "extra.txt"]);
    env.git(&wt, ["commit", "--quiet", "-m", "post-merge extra"]);

    env.run(repo.path(), ["tick"]).success();

    assert!(wt.exists());
    assert!(has_branch(repo.path(), "adhoc/moved"));
    assert!(has_branch(&origin, "adhoc/moved"));
    assert_eq!(submission_count(&env, "demo", &wt), 0);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR11
#[test]
fn merged_submission_with_newer_origin_commits_preserves_origin_branch() {
    let (env, repo, origin, _t3, _nats) = ad_hoc_project(false);
    let wt = add_ad_hoc_worktree(&env, &repo, "origin-adv", "adhoc/origin-adv", true);
    submit_worktree(&env, &wt, None);
    merge_to_origin_main(&repo, "adhoc/origin-adv");

    let pusher = env.path("wt-origin-adv-pusher");
    repo.git([
        "worktree",
        "add",
        "--quiet",
        "--detach",
        pusher.to_str().unwrap(),
        "adhoc/origin-adv",
    ]);
    std::fs::write(pusher.join("remote-only.txt"), "remote\n").unwrap();
    env.git(&pusher, ["add", "remote-only.txt"]);
    env.git(&pusher, ["commit", "--quiet", "-m", "remote advance"]);
    env.git(
        &pusher,
        [
            "push",
            "--quiet",
            "origin",
            "HEAD:refs/heads/adhoc/origin-adv",
        ],
    );
    repo.git(["worktree", "remove", "--force", pusher.to_str().unwrap()]);
    repo.git(["fetch", "--quiet", "origin"]);

    env.run(repo.path(), ["tick"]).success();

    assert!(!wt.exists());
    assert!(!has_branch(repo.path(), "adhoc/origin-adv"));
    assert!(has_branch(&origin, "adhoc/origin-adv"));
    assert_eq!(submission_count(&env, "demo", &wt), 0);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR12
#[test]
fn transient_origin_outage_keeps_merged_submission_owed_until_remote_cleanup_succeeds() {
    let (env, repo, origin, t3, _nats) = ad_hoc_project(false);
    let wt = add_ad_hoc_worktree(&env, &repo, "outage", "adhoc/outage", true);
    submit_worktree(&env, &wt, None);
    merge_to_origin_main(&repo, "adhoc/outage");

    let launches_before = session_launches(&t3);
    let origin_offline = env.path("origin-offline.git");
    std::fs::rename(&origin, &origin_offline).unwrap();

    env.run(repo.path(), ["tick"]).success();

    assert!(!wt.exists());
    assert!(!has_branch(repo.path(), "adhoc/outage"));
    assert_eq!(submission_count(&env, "demo", &wt), 1);

    std::fs::rename(&origin_offline, &origin).unwrap();
    assert!(has_branch(&origin, "adhoc/outage"));

    env.run(repo.path(), ["tick"]).success();

    assert!(!has_branch(&origin, "adhoc/outage"));
    assert_eq!(submission_count(&env, "demo", &wt), 0);
    assert_eq!(session_launches(&t3), launches_before);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR13
#[test]
fn a_conversation_continues_while_its_merged_worktree_is_being_removed() {
    let (env, repo, origin, t3, _nats) = ad_hoc_project(false);
    let wt = add_ad_hoc_worktree(&env, &repo, "continued", "adhoc/continued", true);
    let submitted = git_state_at(&env, &wt);
    seed_worktree_session(&t3, repo.path(), "adhoc-continued", "idle", &wt);
    t3.change(
        "adhoc-continued",
        "branch",
        serde_json::json!("adhoc/continued"),
    );
    submit_worktree(&env, &wt, Some("adhoc-continued"));
    merge_to_origin_main(&repo, "adhoc/continued");
    // Left behind by the submitted worktree only: git ignores it.
    output(&wt);
    t3.flag("adhoc-continued.continue", true);

    env.run(repo.path(), ["tick"]).success();

    assert!(wt.is_dir(), "the conversation has its worktree back");
    assert_eq!(git_state_at(&env, &wt), submitted);
    assert!(!wt.join("target").exists(), "it is the recreated worktree");
    assert!(ad_hoc_staged_beside(&wt).is_empty());
    assert!(has_branch(repo.path(), "adhoc/continued"));
    assert!(has_branch(&origin, "adhoc/continued"));
    assert_eq!(submission_count(&env, "demo", &wt), 0);
}
