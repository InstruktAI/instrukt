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
    assert_eq!(first_stdout, "submitted demo fix/ad-hoc [HEAD] ([SUB])\n");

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

    // 3. Deliberate re-submission of the same head generates a fresh submission_id and occurrence.
    env.instrukt(&wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .success();
    let (sub3, _, stored_head3, _) = active_submission(&env.instrukt_home(), "demo", &wt)?;
    assert_ne!(sub3, sub2);
    assert_eq!(stored_head3, head2);
    let (ev3_id, _) = latest_event(&env.instrukt_home())?;
    assert_ne!(ev3_id, ev2_id);
    assert_eq!(db_counts(&env.instrukt_home())?, (1, 3));
    assert_eq!(local_nats.messages(EventScope::Local.stream()).len(), 3);

    // 4. All refusals leave worktree_submissions and events completely unchanged.
    let counts_before = db_counts(&env.instrukt_home())?;

    // 4a. Primary checkout.
    let primary_err = env
        .instrukt(crew.root())
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&primary_err.get_output().stderr)
            .to_lowercase()
            .contains("primary checkout")
    );

    // 4b. Todo's recorded worktree.
    crew.project.create("tracked", "change", "Tracked work.");
    let worker = crew.worker("tracked", "builder", Some("crew/procedure/build"));
    let todo_wt = Path::new(worker["worktree"].as_str().context("todo worktree")?);
    let todo_err = env
        .instrukt(todo_wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&todo_err.get_output().stderr)
            .to_lowercase()
            .contains("todo")
    );

    // 4c. Canonical default branch in a linked worktree.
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
    let main_err = env
        .instrukt(&main_wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&main_err.get_output().stderr)
            .to_lowercase()
            .contains("canonical")
    );
    crew.project.repo.git([
        "worktree",
        "remove",
        "--force",
        main_wt.to_str().context("utf8 main wt")?,
    ]);
    crew.project.repo.git(["checkout", "--quiet", "main"]);

    // 4d. Detached HEAD in a linked worktree.
    let detached_wt = env.path("detached-wt");
    crew.project.repo.git([
        "worktree",
        "add",
        "--quiet",
        "--detach",
        detached_wt.to_str().context("utf8 detached wt")?,
        "HEAD",
    ]);
    let detached_err = env
        .instrukt(&detached_wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&detached_err.get_output().stderr)
            .to_lowercase()
            .contains("detached")
    );

    // 4e. Dirty working tree: untracked, unstaged, staged.
    std::fs::write(wt.join("untracked.tmp"), "dirty\n")?;
    let untracked_err = env
        .instrukt(&wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&untracked_err.get_output().stderr)
            .to_lowercase()
            .contains("uncommitted")
    );
    std::fs::remove_file(wt.join("untracked.tmp"))?;

    std::fs::write(wt.join("note.txt"), "unstaged edit\n")?;
    env.instrukt(&wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .failure();
    env.git(&wt, ["add", "note.txt"]);
    env.instrukt(&wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .failure();
    env.git(&wt, ["reset", "--hard", "--quiet", "HEAD"]);

    // 4f. Unregistered git repository.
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
    let unreg_err = env
        .instrukt(&unreg_wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&unreg_err.get_output().stderr)
            .to_lowercase()
            .contains("registered")
    );

    // 4g. Company home checkout.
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
    let company_err = env
        .instrukt(&company_wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&company_err.get_output().stderr)
            .to_lowercase()
            .contains("company")
    );

    // 4h. Company-bound session (even with unfocused role).
    {
        let db = Connection::open(env.instrukt_home().join("state/instrukt.db"))?;
        db.execute(
            "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,session,role)
             VALUES ('acme','slack','C1','conv-acme-submit','t3:company-unfocused','operator')",
            [],
        )?;
    }
    let company_sess_err = env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", "company-unfocused")
        .args(["repo", "submit"])
        .assert()
        .failure();
    assert!(
        String::from_utf8_lossy(&company_sess_err.get_output().stderr)
            .to_lowercase()
            .contains("company")
    );

    // 4i. Focused role without `code-commit` hides `submit` in help and refuses execution.
    {
        let db = Connection::open(env.instrukt_home().join("state/instrukt.db"))?;
        db.execute(
            "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session)
             VALUES ('review','sdlc/procedure/review','platform',1,'review',?1,?2,'{}','t3:focused-reviewer')",
            [
                env.home().to_string_lossy().as_ref(),
                r#"{"role":"commit-reviewer"}"#,
            ],
        )?;
    }
    let reviewer_help = env
        .instrukt(&wt)
        .env("T3CODE_THREAD_ID", "focused-reviewer")
        .args(["repo", "--help"])
        .assert()
        .success();
    assert!(
        !String::from_utf8_lossy(&reviewer_help.get_output().stdout).contains("submit"),
        "focused reviewer must not see submit in repo --help"
    );
    env.instrukt(&wt)
        .env("T3CODE_THREAD_ID", "focused-reviewer")
        .args(["repo", "submit"])
        .assert()
        .failure();

    // Confirm zero rows were added by any refusal above.
    assert_eq!(db_counts(&env.instrukt_home())?, counts_before);

    // 5. Project with `modules.events: false` still records submission + local event,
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
    assert_eq!(db_counts(&env.instrukt_home())?, (1, 4));
    env.run(crew.root(), ["tick"]).success();
    assert_eq!(crew.runtime.thread_calls(), threads_before);

    Ok(())
}
