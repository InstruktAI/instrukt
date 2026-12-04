//! `project/instrukt/spec/feature/runner/worktree-submission`: neutral
//! submission of clean, non-canonical ad-hoc linked worktree heads.

use std::path::Path;

use anyhow::Context as _;
use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use instrukt_core::git::canonical_path;
use instrukt_core::state_db::rusqlite::Connection;
use instrukt_runner::transport::EventScope;

use crate::common::nats::NatsServer;
use crate::fixtures::workflow::Crew;

fn db_counts(home: &Path) -> anyhow::Result<(i64, i64)> {
    let db = Connection::open(home.join("state/instrukt.db"))?;
    let subs: i64 = db.query_row("SELECT count(*) FROM worktree_submissions", [], |r| {
        r.get(0)
    })?;
    let events: i64 = db.query_row(
        "SELECT count(*) FROM events WHERE name = 'runner.worktree_submitted'",
        [],
        |r| r.get(0),
    )?;
    Ok((subs, events))
}

fn active_submission(
    home: &Path,
    project: &str,
    worktree: &Path,
) -> anyhow::Result<(String, String, String, Option<String>)> {
    let db = Connection::open(home.join("state/instrukt.db"))?;
    let row = db.query_row(
        "SELECT submission_id, branch, head, session FROM worktree_submissions
         WHERE project = ?1 AND worktree = ?2",
        [project, &canonical_path(worktree).to_string_lossy()],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    Ok(row)
}

fn latest_event(home: &Path) -> anyhow::Result<(String, serde_json::Value)> {
    let db = Connection::open(home.join("state/instrukt.db"))?;
    let (id, raw): (String, String) = db.query_row(
        "SELECT id, envelope FROM events WHERE name = 'runner.worktree_submitted' ORDER BY seq DESC LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok((id, serde_json::from_str(&raw)?))
}

fn refused_stderr(env: &crate::common::TestEnv, dir: &Path) -> String {
    let out = env
        .instrukt(dir)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .failure();
    let canonical = canonical_path(dir).to_string_lossy().into_owned();
    let raw = dir.to_string_lossy();
    String::from_utf8_lossy(&out.get_output().stderr)
        .replace(&canonical, "[WORKTREE]")
        .replace(raw.as_ref(), "[WORKTREE]")
}

// spec: project/instrukt/spec/feature/runner/worktree-submission UC-WS1
#[test]
fn ad_hoc_worktree_submission_records_emits_supersedes_and_refuses_invalid_states()
-> anyhow::Result<()> {
    let crew = Crew::new();
    let env = &crew.project.env;
    let local_nats = NatsServer::new();
    let nats_yaml = local_nats.declaration(env, None);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\n{nats_yaml}"),
    )?;
    crew.project.repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nboard: acme/1\nmodules:\n  todos: true\n  events: true\ngithub:\n  repository: {}\nworkflow:\n  domain: crew\n",
            crate::fixtures::work::REPOSITORY
        ),
    );
    crew.project.repo.commit("enable events for submission");
    crew.project.repo.git(["push", "--quiet", "origin", "main"]);
    env.run(crew.root(), ["sync"]).success();
    // Provision the local JetStream stream before testing immediate announcement.
    env.run(crew.root(), ["tick"]).success();

    // 1. Clean linked ad-hoc worktree with session and ZERO review/CI/exemption gates.
    let wt = env.path("ad-hoc-wt");
    crew.project.repo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        "fix/ad-hoc",
        wt.to_str().context("utf8 worktree")?,
        "main",
    ]);
    std::fs::write(wt.join("note.txt"), "first ad-hoc change\n")?;
    env.git(&wt, ["add", "note.txt"]);
    env.git(&wt, ["commit", "--quiet", "-m", "ad-hoc change 1"]);
    let head1 = env.git(&wt, ["rev-parse", "HEAD"]);

    let first = env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", "ad-hoc-author-1")
        .args(["repo", "submit"])
        .assert()
        .success();
    let (sub1, branch1, stored_head1, session1) =
        active_submission(&env.instrukt_home(), "demo", &wt)?;
    assert_eq!(branch1, "fix/ad-hoc");
    assert_eq!(stored_head1, head1);
    assert_eq!(session1.as_deref(), Some("t3:ad-hoc-author-1"));
    let first_stdout = String::from_utf8_lossy(&first.get_output().stdout)
        .replace(&head1, "[HEAD]")
        .replace(&sub1, "[SUB]");
    insta::assert_snapshot!(first_stdout, @"submitted demo fix/ad-hoc [HEAD] ([SUB])");

    let (ev1_id, ev1) = latest_event(&env.instrukt_home())?;
    assert_eq!(ev1["type"], "runner.worktree_submitted");
    assert_eq!(ev1["subject"], "repository_ref:demo/refs/heads/fix/ad-hoc");
    assert_eq!(ev1["data"]["project"], "demo");
    assert_eq!(ev1["data"]["branch"], "fix/ad-hoc");
    assert_eq!(ev1["data"]["head"], head1);
    assert_eq!(
        ev1["data"]["worktree"],
        canonical_path(&wt).to_string_lossy().as_ref()
    );
    assert_eq!(ev1["data"]["session"], "t3:ad-hoc-author-1");
    assert_eq!(ev1["data"]["submission_id"], sub1);
    assert_eq!(
        ev1["related"],
        serde_json::json!(["session:t3:ad-hoc-author-1"])
    );
    assert_eq!(local_nats.messages(EventScope::Local.stream()).len(), 1);

    // 2. Re-submission after a new commit without caller session supersedes in place.
    std::fs::write(wt.join("note.txt"), "second ad-hoc change\n")?;
    env.git(&wt, ["add", "note.txt"]);
    env.git(&wt, ["commit", "--quiet", "-m", "ad-hoc change 2"]);
    let head2 = env.git(&wt, ["rev-parse", "HEAD"]);
    env.instrukt(&wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .success();
    let (sub2, _, stored_head2, session2) = active_submission(&env.instrukt_home(), "demo", &wt)?;
    assert_ne!(sub2, sub1);
    assert_eq!(stored_head2, head2);
    assert_eq!(session2, None);
    assert_eq!(db_counts(&env.instrukt_home())?, (1, 2));
    let (ev2_id, ev2) = latest_event(&env.instrukt_home())?;
    assert_ne!(ev2_id, ev1_id);
    assert_eq!(ev2["data"]["session"], serde_json::Value::Null);
    assert_eq!(ev2["related"], serde_json::json!([]));
    assert_eq!(local_nats.messages(EventScope::Local.stream()).len(), 2);

    // 3. Refusals required by UC-WS1 and SC-2 leave worktree_submissions and events unchanged.
    let counts_before = db_counts(&env.instrukt_home())?;

    // 3a. Primary checkout.
    insta::assert_snapshot!(
        refused_stderr(env, crew.root()),
        @"instrukt: [WORKTREE] is the repository's primary checkout; ad-hoc work belongs in a linked worktree (`general/policy/commits`)"
    );

    // 3b. Todo's recorded worktree.
    crew.project.create("tracked", "change", "Tracked work.");
    let worker = crew.worker("tracked", "builder", Some("crew/procedure/build"));
    let todo_wt = Path::new(worker["worktree"].as_str().context("todo worktree")?);
    insta::assert_snapshot!(
        refused_stderr(env, todo_wt),
        @"instrukt: [WORKTREE] is a recorded todo worktree of `demo`; hand off todo work through the todo lifecycle (`general/principle/trust-and-guardrails`), not `instrukt repo submit`"
    );

    // 3c. Canonical default branch in a linked worktree.
    let main_wt = env.path("main-linked-wt");
    crew.project
        .repo
        .git(["checkout", "--quiet", "--detach", "HEAD"]);
    crew.project.repo.git([
        "worktree",
        "add",
        "--quiet",
        main_wt.to_str().context("utf8 main wt")?,
        "main",
    ]);
    insta::assert_snapshot!(
        refused_stderr(env, &main_wt),
        @"instrukt: branch `main` is the repository's canonical default branch; submit work from a non-canonical branch (`general/policy/commits`)"
    );
    crew.project.repo.git([
        "worktree",
        "remove",
        "--force",
        main_wt.to_str().context("utf8 main wt")?,
    ]);
    crew.project.repo.git(["checkout", "--quiet", "main"]);

    // 3d. Detached HEAD in a linked worktree.
    let detached_wt = env.path("detached-wt");
    crew.project.repo.git([
        "worktree",
        "add",
        "--quiet",
        "--detach",
        detached_wt.to_str().context("utf8 detached wt")?,
        "HEAD",
    ]);
    insta::assert_snapshot!(
        refused_stderr(env, &detached_wt),
        @"instrukt: [WORKTREE] is on a detached HEAD; attach a non-canonical branch before running `instrukt repo submit` (`general/policy/commits`)"
    );

    // 3e. Dirty working tree (representative uncommitted change).
    std::fs::write(wt.join("untracked.tmp"), "dirty\n")?;
    insta::assert_snapshot!(
        refused_stderr(env, &wt),
        @"instrukt: [WORKTREE] has uncommitted changes; commit or clear staged, unstaged, and untracked changes before running `instrukt repo submit`"
    );
    std::fs::remove_file(wt.join("untracked.tmp"))?;

    // 3f. Unregistered git repository.
    let unreg = env.git_repo("unregistered");
    unreg.commit("initial");
    let unreg_wt = env.path("unregistered-wt");
    unreg.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        "fix/unreg",
        unreg_wt.to_str().context("utf8 unreg wt")?,
        "main",
    ]);
    insta::assert_snapshot!(
        refused_stderr(env, &unreg_wt),
        @"instrukt: [WORKTREE] does not belong to a registered project on this computer; adopt and publish the project with `instrukt init` and `instrukt sync` first"
    );

    // 3g. Company home checkout.
    let company_home = env.instrukt_home().join("companies/acme");
    std::fs::create_dir_all(&company_home)?;
    env.git(&company_home, ["init", "--quiet", "-b", "main"]);
    env.git(&company_home, ["config", "user.email", "test@example.com"]);
    env.git(&company_home, ["config", "user.name", "Test"]);
    std::fs::write(
        company_home.join("instrukt.yaml"),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\n"
        ),
    )?;
    env.git(&company_home, ["add", "instrukt.yaml"]);
    env.git(&company_home, ["commit", "--quiet", "-m", "company root"]);
    let company_wt = env.path("company-wt");
    env.git(
        &company_home,
        [
            "worktree",
            "add",
            "--quiet",
            "-b",
            "proposal/one",
            company_wt.to_str().context("utf8 company wt")?,
            "main",
        ],
    );
    insta::assert_snapshot!(
        refused_stderr(env, &company_wt),
        @"instrukt: company homes submit knowledge proposals through pull-request review (`runner.proposal_approved`), not `instrukt repo submit` (`project/instrukt/spec/domain/company`)"
    );

    // Confirm zero rows were added by any refusal above.
    assert_eq!(db_counts(&env.instrukt_home())?, counts_before);

    // 4. Project with `modules.events: false` still records submission + local event,
    // while `instrukt tick` produces zero standing-agent activation.
    crew.project.repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nboard: acme/1\nmodules:\n  todos: true\n  events: false\ngithub:\n  repository: {}\nworkflow:\n  domain: crew\n",
            crate::fixtures::work::REPOSITORY
        ),
    );
    crew.project.repo.commit("disable events module");
    crew.project.repo.git(["push", "--quiet", "origin", "main"]);
    env.run(crew.root(), ["sync"]).success();

    let threads_before = crew.runtime.thread_calls();
    env.instrukt(&wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .success();
    assert_eq!(db_counts(&env.instrukt_home())?, (1, 3));
    env.run(crew.root(), ["tick"]).success();
    assert_eq!(crew.runtime.thread_calls(), threads_before);

    Ok(())
}
