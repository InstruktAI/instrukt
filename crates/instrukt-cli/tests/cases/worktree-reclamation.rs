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

/// Sets up an isolated project with `events: true` (and NO `todos: true`), a bare
/// `origin` remote, a running NATS server, and `FakeT3`.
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
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  events: true\n{regen_yaml}"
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

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR3
#[test]
fn submitted_ad_hoc_worktrees_reclaim_declared_output_while_waiting_for_integration() {
    let (env, repo, _origin, t3, _nats) = ad_hoc_project(true);

    let wt_idle = add_ad_hoc_worktree(&env, &repo, "idle", "adhoc/idle", false);
    let wt_moved = add_ad_hoc_worktree(&env, &repo, "moved", "adhoc/moved", false);
    let wt_switched = add_ad_hoc_worktree(&env, &repo, "switched", "adhoc/switched", false);
    let wt_dirty = add_ad_hoc_worktree(&env, &repo, "dirty", "adhoc/dirty", false);
    let wt_active = add_ad_hoc_worktree(&env, &repo, "active", "adhoc/active", false);
    let wt_subagent = add_ad_hoc_worktree(&env, &repo, "subagent", "adhoc/subagent", false);
    let wt_unobs = add_ad_hoc_worktree(&env, &repo, "unobs", "adhoc/unobs", false);

    for wt in [
        &wt_idle,
        &wt_moved,
        &wt_switched,
        &wt_dirty,
        &wt_active,
        &wt_subagent,
        &wt_unobs,
    ] {
        output(wt);
    }

    // Idle T3 thread in wt_idle
    t3.seed("adhoc-idle", repo.path(), "idle", "work");
    t3.set_status("adhoc-idle", "idle");
    t3.change("adhoc-idle", "worktreePath", serde_json::json!(wt_idle));

    // Active T3 thread in wt_active
    t3.seed("adhoc-active", repo.path(), "active", "work");
    t3.set_status("adhoc-active", "running");
    t3.change("adhoc-active", "worktreePath", serde_json::json!(wt_active));

    // Delegated subagent in wt_subagent whose parent is parked in waiting at project root
    t3.seed("adhoc-parent", repo.path(), "parent", "work");
    t3.park_on_delegate("adhoc-parent", "subagent");
    t3.spawn_subagent(
        "adhoc-parent",
        "adhoc-child",
        repo.path(),
        &wt_subagent,
        "running",
    );

    // Submit all 7 clean worktrees (without requiring modules.todos)
    env.instrukt(&wt_idle)
        .env("T3CODE_THREAD_ID", "adhoc-idle")
        .args(["repo", "submit"])
        .assert()
        .success();
    env.instrukt(&wt_active)
        .env("T3CODE_THREAD_ID", "adhoc-active")
        .args(["repo", "submit"])
        .assert()
        .success();
    for wt in [&wt_moved, &wt_switched, &wt_dirty, &wt_subagent] {
        env.run(wt, ["repo", "submit"]).success();
    }

    // Mutate guarded worktrees after submission
    std::fs::write(wt_moved.join("newer.txt"), "newer\n").unwrap();
    env.git(&wt_moved, ["add", "newer.txt"]);
    env.git(&wt_moved, ["commit", "--quiet", "-m", "newer commit"]);
    env.git(&wt_switched, ["checkout", "--quiet", "-b", "adhoc/other"]);
    std::fs::write(wt_dirty.join("uncommitted.txt"), "dirty\n").unwrap();

    let before_idle = git_state_at(&env, &wt_idle);
    let start_or_send_before = session_launches(&t3);

    env.run(repo.path(), ["tick"]).success();

    // Waiting clean + idle worktree had declared build/out removed and stayed intact
    assert!(!wt_idle.join("build/out").exists());
    assert!(ad_hoc_staged_beside(&wt_idle).is_empty());
    assert_eq!(git_state_at(&env, &wt_idle), before_idle);
    assert!(wt_idle.join("target/debug/app").is_file());
    assert!(wt_idle.join("out/keep.txt").is_file());
    assert!(wt_idle.join("vendored/lib.txt").is_file());
    assert_eq!(submission_count(&env, "demo", &wt_idle), 1);

    // Every guarded waiting worktree kept its declared output
    assert!(wt_moved.join("build/out/app").is_file());
    assert!(wt_switched.join("build/out/app").is_file());
    assert!(wt_dirty.join("build/out/app").is_file());
    assert!(wt_active.join("build/out/app").is_file());
    assert!(wt_subagent.join("build/out/app").is_file());

    // Unobservable runtime state fails closed (keeps output) then reclaims once observable
    env.run(&wt_unobs, ["repo", "submit"]).success();
    t3.flag("family-failure", true);
    t3.seed("adhoc-unobs", repo.path(), "unobs", "work");
    t3.set_status("adhoc-unobs", "idle");
    t3.change("adhoc-unobs", "worktreePath", serde_json::json!(wt_unobs));
    env.instrukt(&wt_unobs)
        .env("T3CODE_THREAD_ID", "adhoc-unobs")
        .args(["repo", "submit"])
        .assert()
        .success();
    env.run(repo.path(), ["tick"]).success();
    assert!(wt_unobs.join("build/out/app").is_file());

    t3.flag("family-failure", false);
    env.run(repo.path(), ["tick"]).success();
    assert!(!wt_unobs.join("build/out").exists());

    // Mechanical: no agent thread was started or messaged
    assert_eq!(session_launches(&t3), start_or_send_before);
}

// spec: project/instrukt/spec/feature/runner/worktree-reclamation UC-WR4
#[test]
fn merged_submitted_ad_hoc_worktrees_and_branches_are_removed_mechanically() {
    let (env, repo, origin, t3, _nats) = ad_hoc_project(false);

    let wt_merged = add_ad_hoc_worktree(&env, &repo, "merged", "adhoc/merged", true);
    let wt_local_only = add_ad_hoc_worktree(&env, &repo, "local-only", "adhoc/local-only", false);
    let wt_dirty = add_ad_hoc_worktree(&env, &repo, "dirty", "adhoc/dirty", true);
    let wt_locked = add_ad_hoc_worktree(&env, &repo, "locked", "adhoc/locked", true);
    let wt_active = add_ad_hoc_worktree(&env, &repo, "active", "adhoc/active", true);
    let wt_moved = add_ad_hoc_worktree(&env, &repo, "moved", "adhoc/moved", true);
    let wt_switched = add_ad_hoc_worktree(&env, &repo, "switched", "adhoc/switched", true);
    let wt_detached = add_ad_hoc_worktree(&env, &repo, "detached", "adhoc/detached", true);
    let wt_origin_adv = add_ad_hoc_worktree(&env, &repo, "origin-adv", "adhoc/origin-adv", true);
    let wt_shared_a = add_ad_hoc_worktree(&env, &repo, "shared-a", "adhoc/shared", true);

    t3.seed("merged-active", repo.path(), "active", "work");
    t3.set_status("merged-active", "running");
    t3.change(
        "merged-active",
        "worktreePath",
        serde_json::json!(wt_active),
    );

    for wt in [
        &wt_merged,
        &wt_local_only,
        &wt_dirty,
        &wt_locked,
        &wt_moved,
        &wt_switched,
        &wt_detached,
        &wt_origin_adv,
        &wt_shared_a,
    ] {
        env.run(wt, ["repo", "submit"]).success();
    }
    env.instrukt(&wt_active)
        .env("T3CODE_THREAD_ID", "merged-active")
        .args(["repo", "submit"])
        .assert()
        .success();

    // Merge all submitted branch heads into origin/main
    for branch in [
        "adhoc/merged",
        "adhoc/local-only",
        "adhoc/dirty",
        "adhoc/locked",
        "adhoc/active",
        "adhoc/moved",
        "adhoc/switched",
        "adhoc/detached",
        "adhoc/origin-adv",
        "adhoc/shared",
    ] {
        repo.git([
            "merge",
            "--quiet",
            "--no-ff",
            "-m",
            &format!("merge {branch}"),
            branch,
        ]);
    }
    repo.git(["push", "--quiet", "origin", "main"]);
    repo.git(["fetch", "--quiet", "origin"]);

    // Prepare post-merge guard conditions:
    // 1. Dirty worktree -> held
    std::fs::write(wt_dirty.join("uncommitted.txt"), "unsaved\n").unwrap();
    // 2. Locked worktree -> held
    repo.git(["worktree", "lock", wt_locked.to_str().unwrap()]);
    // 3. Moved worktree (newer commit on same branch) -> untouched + local/origin untouched + retired
    std::fs::write(wt_moved.join("extra.txt"), "extra\n").unwrap();
    env.git(&wt_moved, ["add", "extra.txt"]);
    env.git(&wt_moved, ["commit", "--quiet", "-m", "post-merge extra"]);
    // 4. Switched worktree -> untouched, local+origin deleted, retired
    env.git(
        &wt_switched,
        ["checkout", "--quiet", "-b", "adhoc/switched-away"],
    );
    // 5. Detached worktree -> untouched, local+origin deleted, retired
    env.git(&wt_detached, ["checkout", "--quiet", "--detach"]);
    // 6. Remote origin branch advanced beyond submitted head -> worktree & local deleted, origin untouched, retired
    let tmp_adv = env.path("wt-origin-adv-pusher");
    repo.git([
        "worktree",
        "add",
        "--quiet",
        "--detach",
        tmp_adv.to_str().unwrap(),
        "adhoc/origin-adv",
    ]);
    std::fs::write(tmp_adv.join("remote-only.txt"), "remote\n").unwrap();
    env.git(&tmp_adv, ["add", "remote-only.txt"]);
    env.git(&tmp_adv, ["commit", "--quiet", "-m", "remote advance"]);
    env.git(
        &tmp_adv,
        [
            "push",
            "--quiet",
            "origin",
            "HEAD:refs/heads/adhoc/origin-adv",
        ],
    );
    repo.git(["worktree", "remove", "--force", tmp_adv.to_str().unwrap()]);
    repo.git(["fetch", "--quiet", "origin"]);
    // 7. Local branch checked out in another worktree while original worktree is gone -> local & origin untouched, retired
    repo.git(["worktree", "remove", wt_shared_a.to_str().unwrap()]);
    let wt_shared_b = env.path("wt-shared-b");
    repo.git([
        "worktree",
        "add",
        "--quiet",
        wt_shared_b.to_str().unwrap(),
        "adhoc/shared",
    ]);

    let has_local = |branch: &str| {
        instrukt_core::git::ref_tip(repo.path(), &format!("refs/heads/{branch}"))
            .unwrap()
            .is_some()
    };
    let has_origin = |branch: &str| {
        instrukt_core::git::ref_tip(&origin, &format!("refs/heads/{branch}"))
            .unwrap()
            .is_some()
    };

    let start_or_send_before = session_launches(&t3);

    // First tick
    env.run(repo.path(), ["tick"]).success();

    // Happy path (pushed): worktree, local branch, origin branch removed; submission retired
    assert!(!wt_merged.exists());
    assert!(!has_local("adhoc/merged"));
    assert!(!has_origin("adhoc/merged"));
    assert_eq!(submission_count(&env, "demo", &wt_merged), 0);

    // Happy path (unpushed): worktree & local branch removed; submission retired
    assert!(!wt_local_only.exists());
    assert!(!has_local("adhoc/local-only"));
    assert_eq!(submission_count(&env, "demo", &wt_local_only), 0);

    // Held worktrees: worktree, local branch, origin branch, AND submission ALL stay!
    for (wt, branch) in [
        (&wt_dirty, "adhoc/dirty"),
        (&wt_locked, "adhoc/locked"),
        (&wt_active, "adhoc/active"),
    ] {
        assert!(wt.exists(), "held worktree {branch} must stay");
        assert!(has_local(branch), "held local branch {branch} must stay");
        assert!(has_origin(branch), "held origin branch {branch} must stay");
        assert_eq!(submission_count(&env, "demo", wt), 1);
    }

    // Moved worktree: worktree, local branch, and origin branch untouched; submission retired
    assert!(wt_moved.exists());
    assert!(has_local("adhoc/moved"));
    assert!(has_origin("adhoc/moved"));
    assert_eq!(submission_count(&env, "demo", &wt_moved), 0);

    // Switched & detached worktrees: worktrees untouched; local & origin branches deleted; retired
    assert!(wt_switched.exists());
    assert!(!has_local("adhoc/switched"));
    assert!(!has_origin("adhoc/switched"));
    assert_eq!(submission_count(&env, "demo", &wt_switched), 0);

    assert!(wt_detached.exists());
    assert!(!has_local("adhoc/detached"));
    assert!(!has_origin("adhoc/detached"));
    assert_eq!(submission_count(&env, "demo", &wt_detached), 0);

    // Remote-advanced branch: worktree & local deleted; origin branch untouched; retired
    assert!(!wt_origin_adv.exists());
    assert!(!has_local("adhoc/origin-adv"));
    assert!(has_origin("adhoc/origin-adv"));
    assert_eq!(submission_count(&env, "demo", &wt_origin_adv), 0);

    // Local branch checked out in wt_shared_b: local & origin untouched; retired
    assert!(has_local("adhoc/shared"));
    assert!(has_origin("adhoc/shared"));
    assert_eq!(submission_count(&env, "demo", &wt_shared_a), 0);

    // Unobservable runtime holds wt_active even after setting it idle, then releases when observable
    t3.set_status("merged-active", "idle");
    t3.flag("family-failure", true);
    env.run(repo.path(), ["tick"]).success();
    assert!(wt_active.exists());
    assert!(has_local("adhoc/active"));
    assert!(has_origin("adhoc/active"));
    assert_eq!(submission_count(&env, "demo", &wt_active), 1);

    // Release all three held conditions during an ordinary external origin outage:
    // local worktrees and local branches are removed, while the unavailable origin
    // keeps each submission active and owed for retry rather than retiring it.
    t3.flag("family-failure", false);
    std::fs::remove_file(wt_dirty.join("uncommitted.txt")).unwrap();
    repo.git(["worktree", "unlock", wt_locked.to_str().unwrap()]);
    let origin_offline = env.path("origin-offline.git");
    std::fs::rename(&origin, &origin_offline).unwrap();
    env.run(repo.path(), ["tick"]).success();

    for (wt, branch) in [
        (&wt_dirty, "adhoc/dirty"),
        (&wt_locked, "adhoc/locked"),
        (&wt_active, "adhoc/active"),
    ] {
        assert!(!wt.exists(), "released worktree {branch} must be removed");
        assert!(
            !has_local(branch),
            "released local branch {branch} must be deleted"
        );
        assert_eq!(
            submission_count(&env, "demo", wt),
            1,
            "transient origin failure must keep submission {branch} active for retry"
        );
    }

    // Once origin returns, the next invocation completes the owed remote deletion
    // and retires each settled submission.
    std::fs::rename(&origin_offline, &origin).unwrap();
    for branch in ["adhoc/dirty", "adhoc/locked", "adhoc/active"] {
        assert!(
            has_origin(branch),
            "origin branch {branch} must still exist before retry"
        );
    }
    env.run(repo.path(), ["tick"]).success();

    for (wt, branch) in [
        (&wt_dirty, "adhoc/dirty"),
        (&wt_locked, "adhoc/locked"),
        (&wt_active, "adhoc/active"),
    ] {
        assert!(
            !has_origin(branch),
            "retried origin branch {branch} must be deleted"
        );
        assert_eq!(submission_count(&env, "demo", wt), 0);
    }

    // Mechanical: no agent session started or messaged
    assert_eq!(session_launches(&t3), start_or_send_before);
}
