//! `project/instrukt/spec/feature/runner/worktree-submission`: neutral
//! submission of clean, non-canonical ad-hoc linked worktree heads.

use std::path::{Path, PathBuf};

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

fn submission_project() -> anyhow::Result<(Crew, NatsServer)> {
    let crew = Crew::new();
    let env = &crew.project.env;
    let local_nats = NatsServer::new();
    let nats_yaml = local_nats.declaration(env, None);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\n  disk_headroom_floor: 1\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n{nats_yaml}"
        ),
    )?;
    crew.project.repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nboard: acme/1\nmodules:\n  todos: true\ngithub:\n  repository: {}\nworkflow:\n  domain: crew\n",
            crate::fixtures::work::REPOSITORY
        ),
    );
    crew.project.repo.commit("enable events for submission");
    crew.project.repo.git(["push", "--quiet", "origin", "main"]);
    env.run(crew.root(), ["sync"]).success();
    // Provision the local JetStream stream before testing immediate announcement.
    env.run(crew.root(), ["tick"]).success();
    Ok((crew, local_nats))
}

fn clean_ad_hoc_worktree(crew: &Crew) -> anyhow::Result<(PathBuf, String)> {
    let env = &crew.project.env;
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
    let head = env.git(&wt, ["rev-parse", "HEAD"]);
    Ok((wt, head))
}

// spec: project/instrukt/spec/feature/runner/worktree-submission UC-WS1
#[test]
fn submit_records_and_publishes_clean_ad_hoc_worktree_head() -> anyhow::Result<()> {
    let (crew, local_nats) = submission_project()?;
    let env = &crew.project.env;
    let (wt, head1) = clean_ad_hoc_worktree(&crew)?;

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

    let (_, ev1) = latest_event(&env.instrukt_home())?;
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
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/worktree-submission UC-WS2
#[test]
fn resubmit_supersedes_active_submission_without_guessing_session() -> anyhow::Result<()> {
    let (crew, local_nats) = submission_project()?;
    let env = &crew.project.env;
    let (wt, _) = clean_ad_hoc_worktree(&crew)?;

    env.instrukt(&wt)
        .env("T3CODE_THREAD_ID", "ad-hoc-author-1")
        .args(["repo", "submit"])
        .assert()
        .success();
    let (sub1, _, _, _) = active_submission(&env.instrukt_home(), "demo", &wt)?;
    let (ev1_id, _) = latest_event(&env.instrukt_home())?;

    std::fs::write(wt.join("note.txt"), "second ad-hoc change\n")?;
    env.git(&wt, ["add", "note.txt"]);
    env.git(&wt, ["commit", "--quiet", "-m", "ad-hoc change 2"]);
    let head2 = env.git(&wt, ["rev-parse", "HEAD"]);

    let second = env
        .instrukt(&wt)
        .env_remove("T3CODE_THREAD_ID")
        .args(["repo", "submit"])
        .assert()
        .success();
    let (sub2, branch2, stored_head2, session2) =
        active_submission(&env.instrukt_home(), "demo", &wt)?;
    assert_ne!(sub2, sub1);
    assert_eq!(branch2, "fix/ad-hoc");
    assert_eq!(stored_head2, head2);
    assert_eq!(session2, None);
    let second_stdout = String::from_utf8_lossy(&second.get_output().stdout)
        .replace(&head2, "[HEAD]")
        .replace(&sub2, "[SUB]");
    insta::assert_snapshot!(second_stdout, @"submitted demo fix/ad-hoc [HEAD] ([SUB])");

    assert_eq!(db_counts(&env.instrukt_home())?, (1, 2));
    let (ev2_id, ev2) = latest_event(&env.instrukt_home())?;
    assert_ne!(ev2_id, ev1_id);
    assert_eq!(ev2["data"]["head"], head2);
    assert_eq!(ev2["data"]["submission_id"], sub2);
    assert_eq!(ev2["data"]["session"], serde_json::Value::Null);
    assert_eq!(ev2["related"], serde_json::json!([]));
    assert_eq!(local_nats.messages(EventScope::Local.stream()).len(), 2);
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/worktree-submission UC-WS3
#[test]
fn submit_refuses_dirty_ad_hoc_worktree_without_mutating_state() -> anyhow::Result<()> {
    let (crew, local_nats) = submission_project()?;
    let env = &crew.project.env;
    let (wt, _) = clean_ad_hoc_worktree(&crew)?;
    // Representative row of UC-WS3 Scenario Outline (dirty working tree); remaining
    // pure eligibility rules are covered by colocated unit tests in worktree_submission.rs.
    std::fs::write(wt.join("untracked.tmp"), "dirty\n")?;

    insta::assert_snapshot!(
        refused_stderr(env, &wt),
        @"instrukt: [WORKTREE] has uncommitted changes; commit or clear staged, unstaged, and untracked changes before running `instrukt repo submit`"
    );
    assert_eq!(db_counts(&env.instrukt_home())?, (0, 0));
    assert!(local_nats.messages(EventScope::Local.stream()).is_empty());
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/worktree-submission UC-WS4
#[test]
fn submit_refuses_todo_owned_worktree_without_mutating_state() -> anyhow::Result<()> {
    let (crew, local_nats) = submission_project()?;
    let env = &crew.project.env;
    crew.project.create("tracked", "change", "Tracked work.");
    let worker = crew.worker("tracked", "builder", Some("crew/procedure/build"));
    let todo_wt = Path::new(worker["worktree"].as_str().context("todo worktree")?);

    insta::assert_snapshot!(
        refused_stderr(env, todo_wt),
        @"instrukt: [WORKTREE] is a recorded todo worktree of `demo`; hand off todo work through the todo lifecycle (`general/principle/trust-and-guardrails`), not `instrukt repo submit`"
    );
    assert_eq!(db_counts(&env.instrukt_home())?, (0, 0));
    assert!(local_nats.messages(EventScope::Local.stream()).is_empty());
    Ok(())
}

#[test]
fn submit_admits_registered_project_under_company_projects_and_still_refuses_company_home()
-> anyhow::Result<()> {
    let env = crate::common::TestEnv::new();
    let local_nats = NatsServer::new();
    let nats_yaml = local_nats.declaration(&env, None);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\n  disk_headroom_floor: 1\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n{nats_yaml}"
        ),
    )?;

    // 1. Register an ordinary project located under `<instrukt_home>/companies/acme/projects/app/`.
    let origin = env.path("origins/app.git");
    std::fs::create_dir_all(&origin)?;
    env.git(&origin, ["init", "--bare", "--initial-branch=main"]);
    let app_dir = env.instrukt_home().join("companies/acme/projects/app");
    std::fs::create_dir_all(&app_dir)?;
    env.git(&app_dir, ["init", "--initial-branch=main"]);
    env.git(
        &app_dir,
        ["remote", "add", "origin", origin.to_str().unwrap()],
    );
    std::fs::write(
        app_dir.join("instrukt.yaml"),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: app\nmodules:\n  todos: false\n"
        ),
    )?;
    env.git(&app_dir, ["add", "instrukt.yaml"]);
    env.git(&app_dir, ["commit", "--quiet", "-m", "initial app"]);
    env.git(&app_dir, ["push", "--quiet", "-u", "origin", "main"]);
    env.run(&app_dir, ["sync"]).success();
    env.run(&app_dir, ["tick"]).success();

    let app_wt = env.instrukt_home().join("companies/acme/projects/app-wt");
    env.git(
        &app_dir,
        [
            "worktree",
            "add",
            "--quiet",
            "-b",
            "fix/company-app",
            app_wt.to_str().context("utf8 app worktree")?,
            "main",
        ],
    );
    std::fs::write(app_wt.join("change.txt"), "company project change\n")?;
    env.git(&app_wt, ["add", "change.txt"]);
    env.git(&app_wt, ["commit", "--quiet", "-m", "company project fix"]);
    let app_head = env.git(&app_wt, ["rev-parse", "HEAD"]);

    // Seed a company-bound standing conversation session (`@tech` / `company-agent`).
    {
        let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
        let mut db = instrukt_core::state_db::StateDb::open(&home)?;
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
                "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,session,role) VALUES ('acme','slack','C1','conv-tech','t3:tech-conv','company-agent')",
                [],
            )
            .unwrap();
            Ok(())
        })?;
    }

    // Submitting from a standing company-bound session in a linked worktree under
    // `<instrukt_home>/companies/acme/projects/` succeeds cleanly.
    let submitted = env
        .instrukt(&app_wt)
        .env("T3CODE_THREAD_ID", "tech-conv")
        .args(["repo", "submit"])
        .assert()
        .success();
    let (sub_id, branch, stored_head, session) =
        active_submission(&env.instrukt_home(), "app", &app_wt)?;
    assert_eq!(branch, "fix/company-app");
    assert_eq!(stored_head, app_head);
    assert_eq!(session.as_deref(), Some("t3:tech-conv"));
    let stdout_text = String::from_utf8_lossy(&submitted.get_output().stdout)
        .replace(&app_head, "[HEAD]")
        .replace(&sub_id, "[SUB]");
    insta::assert_snapshot!(stdout_text, @"submitted app fix/company-app [HEAD] ([SUB])");
    assert_eq!(db_counts(&env.instrukt_home())?, (1, 1));
    assert_eq!(local_nats.messages(EventScope::Local.stream()).len(), 1);

    // 2. A company home repository (`company_repository: true`) is still refused
    //    with `SubmissionError::CompanyHome`, mutating nothing.
    let company_home = env.instrukt_home().join("companies/home-repo");
    std::fs::create_dir_all(&company_home)?;
    env.git(&company_home, ["init", "--initial-branch=main"]);
    std::fs::write(
        company_home.join("instrukt.yaml"),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-home-repo\ncompany_repository: true\n"
        ),
    )?;
    env.git(&company_home, ["add", "instrukt.yaml"]);
    env.git(&company_home, ["commit", "--quiet", "-m", "company home"]);
    let company_wt = env.path("company-home-wt");
    env.git(
        &company_home,
        [
            "worktree",
            "add",
            "--quiet",
            "-b",
            "proposal/note",
            company_wt.to_str().context("utf8 company worktree")?,
            "main",
        ],
    );
    insta::assert_snapshot!(
        refused_stderr(&env, &company_wt),
        @"instrukt: company homes submit knowledge proposals through pull-request review (`runner.proposal_approved`), not `instrukt repo submit` (`project/instrukt/spec/domain/company`)"
    );
    assert_eq!(db_counts(&env.instrukt_home())?, (1, 1));
    assert_eq!(local_nats.messages(EventScope::Local.stream()).len(), 1);
    Ok(())
}
