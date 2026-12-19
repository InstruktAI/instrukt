//! Real-binary CLI + runner integration tests for contributor pull-request
//! intake (`project/instrukt/spec/feature/runner/contributor-pull-requests`,
//! `UC-CPR1`–`UC-CPR4`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::{Context, Result, anyhow};
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use serde_json::{Value, json};

use crate::common::github::{FakeGitHub, PullSeed};
use crate::common::{Repo, TestEnv};
use crate::fixtures::documented::{snippet, sync};
use crate::fixtures::reviewed::{REPOSITORY, REVIEWER_APP};
use crate::fixtures::runtime::{FakeRuntime, global_layer_with};

/// Minimal loopback OpenAI-compatible endpoint recording every request and
/// returning deterministic screening (`benign`) and assessment JSON answers.
struct FakeLlmServer {
    base_url: String,
    requests: Arc<Mutex<Vec<Value>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FakeLlmServer {
    fn start(screening_flagged: bool) -> Result<Self> {
        let server =
            tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("bind fake llm: {e}"))?;
        let addr = server
            .server_addr()
            .to_ip()
            .ok_or_else(|| anyhow!("missing fake llm ip"))?;
        let base_url = format!("http://127.0.0.1:{}/v1", addr.port());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs = Arc::clone(&requests);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok(Some(mut req)) = server.recv_timeout(std::time::Duration::from_millis(20))
                else {
                    continue;
                };
                let mut body_text = String::new();
                let _ = req.as_reader().read_to_string(&mut body_text);
                let parsed: Value = serde_json::from_str(&body_text).unwrap_or(Value::Null);
                let prompt = parsed["messages"][0]["content"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                if let Ok(mut guard) = reqs.lock() {
                    guard.push(parsed);
                }

                let content = if prompt.contains("BEGIN UNTRUSTED PROPOSAL DATA") {
                    json!({
                        "summary": "Fixes a concrete typo in CLI help output.",
                        "problem_judgment": "States a real typo encountered during CLI use.",
                        "change_verification_judgment": "Names the exact command run and observed output.",
                        "doc_snippet_judgment": "No documentation snippets under docs/ are modified.",
                        "recommendation": "adopt"
                    })
                    .to_string()
                } else if screening_flagged {
                    json!({"verdict": "flagged", "reason": "suspicious directive"}).to_string()
                } else {
                    json!({"verdict": "benign"}).to_string()
                };

                let reply = json!({
                    "choices": [{
                        "finish_reason": "stop",
                        "message": { "content": content }
                    }]
                })
                .to_string();
                let mut response = tiny_http::Response::from_string(reply);
                if let Ok(header) =
                    tiny_http::Header::from_bytes("Content-Type", "application/json")
                {
                    response = response.with_header(header);
                }
                let _ = req.respond(response);
            }
        });

        Ok(Self {
            base_url,
            requests,
            stop,
            handle: Some(handle),
        })
    }

    fn requests(&self) -> Result<Vec<Value>> {
        self.requests
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_| anyhow!("fake llm request lock poisoned"))
    }
}

impl Drop for FakeLlmServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct IntakeFixture {
    env: TestEnv,
    github: FakeGitHub,
    llm: FakeLlmServer,
    repo: Repo,
    origin: PathBuf,
    notify_log: PathBuf,
    _rt: FakeRuntime,
}

const PR_TEMPLATE: &str = "\
## Problem\n\
<!-- Describe the problem -->\n\n\
## How it was found\n\
<!-- How you found it -->\n\n\
## What changed\n\
<!-- What changed -->\n\n\
## How it was checked and what was observed\n\
<!-- Commands and observations -->\n\n\
## Documentation snippet changes\n\
<!-- Note any docs/ snippet changes -->\n";

const VALID_PR_BODY: &str = "\
## Problem\n\
The status help text misspells a word.\n\n\
## How it was found\n\
Ran `instrukt status --help` during onboarding.\n\n\
## What changed\n\
Corrected the typo in `src/help.txt`.\n\n\
## How it was checked and what was observed\n\
Ran `cat src/help.txt` and observed the corrected spelling.\n\n\
## Documentation snippet changes\n\
None.\n";

impl IntakeFixture {
    fn opted_in(screening_flagged: bool) -> Result<Self> {
        let mut env = TestEnv::new();
        let github = crate::common::github::start();
        github.add_repo(REPOSITORY)?;
        let llm = FakeLlmServer::start(screening_flagged)?;
        let rt = FakeRuntime::new(&env, "rt", false);

        // `global_layer_with` already configures `runner.notify` writing to
        // `rt.state_dir().join("notifications")` (one reference per line).
        let notify_log = rt.state_dir().join("notifications");
        let extra = format!(
            "ticks: off\nllm:\n  screening:\n    - url: {}\n      model: plain-model\n",
            llm.base_url,
        );
        global_layer_with(&env, "", &[&rt], &extra);
        env.configure_github(&github);
        env.set_env("GITHUB_TOKEN", "test-token");

        let repo = env.git_repo("demo");
        repo.write(
            "instrukt.yaml",
            &format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: true}}\ngithub: {{repository: {REPOSITORY}}}\nreview: {{automatic: true, contributor_intake: true}}\n"
            ),
        );
        repo.write(".github/pull_request_template.md", PR_TEMPLATE);
        repo.write("src/help.txt", "stauts\n");
        repo.write(
            "docs/domain/sdlc/workflow/workflow.yaml",
            include_str!("../../../../docs/domain/sdlc/workflow/workflow.yaml"),
        );
        repo.write(
            "docs/domain/sdlc/procedure/lifecycle/overview.md",
            &snippet(
                "procedure",
                "Lifecycle Overview",
                "Drive a todo end-to-end as its continuing engineering owner.",
                "role: todo-owner\nparameters:\n  - name: slug\n    required: true\n",
                &[],
                "Own the todo end to end.\n",
            ),
        );
        repo.write(
            "docs/domain/sdlc/procedure/lifecycle/work/review-commits.md",
            &snippet(
                "procedure",
                "Review Commits",
                "Review a committed head independently and record the verdict.",
                "role: commit-reviewer\nsubscriptions:\n  - runner.review_needed\n  - runner.review_successor_needed\nsubscription_home: project\nsubscription_identity: subject\nsubscription_attendance: unattended\nparameters:\n  - name: slug\n    required: false\n",
                &[],
                "Review the head.\n",
            ),
        );
        repo.commit("init: project with contributor intake enabled");
        sync(&env, &repo);
        if !repo.git(["status", "--porcelain"]).is_empty() {
            repo.commit("fixture: generated publication files");
        }
        let origin = env.bare_remote("demo-origin");
        let origin_str = origin
            .to_str()
            .ok_or_else(|| anyhow!("non-utf8 origin path"))?;
        repo.git(["remote", "add", "origin", origin_str]);
        repo.git(["push", "--quiet", "-u", "origin", "main"]);
        github.set_branch(REPOSITORY, "main", &repo.head())?;

        // Grant required permissions to project, author, and reviewer Apps.
        github.set_installation_permissions(
            1,
            json!({"contents":"read","pull_requests":"read","issues":"write","checks":"read"}),
        )?;
        github.set_installation_permissions(
            2,
            json!({"contents":"write","pull_requests":"write","issues":"write","checks":"read"}),
        )?;
        github.set_installation_permissions(
            REVIEWER_APP,
            json!({"contents":"read","pull_requests":"write","statuses":"write","issues":"write","checks":"read"}),
        )?;

        Ok(Self {
            env,
            github,
            llm,
            repo,
            origin,
            notify_log,
            _rt: rt,
        })
    }

    fn tick(&self) {
        let run = self.env.run(self.env.home(), ["tick"]);
        let output = run.get_output();
        assert!(
            output.status.success(),
            "tick failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn tick_at(&self, when: jiff::Timestamp) {
        self.env
            .instrukt(self.env.home())
            .env("INSTRUKT_NOW", when.to_string())
            .args(["tick"])
            .assert()
            .success();
    }

    fn seed_outside_pr(
        &self,
        branch: &str,
        head_sha: &str,
        title: &str,
        body: &str,
        files: Vec<Value>,
    ) -> Result<u64> {
        self.github.set_branch(REPOSITORY, branch, head_sha)?;
        let pr = self.github.seed_pull(
            REPOSITORY,
            PullSeed {
                title: title.to_owned(),
                head: branch.to_owned(),
                base: "main".to_owned(),
                draft: false,
                login: Some("stranger".to_owned()),
                association: Some("FIRST_TIME_CONTRIBUTOR".to_owned()),
                fork: Some("stranger/demo".to_owned()),
            },
        )?;
        self.github.set_issue_body(REPOSITORY, pr, body)?;
        self.github.set_pull_files(REPOSITORY, pr, files)?;
        Ok(pr)
    }
}

/// Commits two distinct contributor commits in an isolated fork clone and
/// pushes them to `refs/pull/<pr_number>/head` on the bare `origin` remote.
fn push_fork_commits(
    env: &TestEnv,
    origin: &Path,
    pr_number: u64,
    branch_name: &str,
) -> Result<(String, String, String)> {
    let fork_dir = env.path(&format!("fork-{branch_name}"));
    let origin_str = origin
        .to_str()
        .ok_or_else(|| anyhow!("non-utf8 origin path"))?;
    let fork_str = fork_dir
        .to_str()
        .ok_or_else(|| anyhow!("non-utf8 fork path"))?;
    let out = std::process::Command::new("git")
        .args(["clone", "--quiet", origin_str, fork_str])
        .output()
        .context("clone fork")?;
    assert!(out.status.success(), "clone fork failed");
    let run_git = |args: &[&str]| -> Result<String> {
        let res = std::process::Command::new("git")
            .current_dir(&fork_dir)
            .env("GIT_AUTHOR_NAME", "Alice Contributor")
            .env("GIT_AUTHOR_EMAIL", "alice@example.org")
            .env("GIT_COMMITTER_NAME", "Alice Contributor")
            .env("GIT_COMMITTER_EMAIL", "alice@example.org")
            .args(args)
            .output()
            .with_context(|| format!("git {args:?}"))?;
        assert!(
            res.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&res.stderr)
        );
        Ok(String::from_utf8(res.stdout)?.trim().to_owned())
    };
    run_git(&["config", "commit.gpgsign", "false"])?;
    run_git(&["checkout", "-qb", branch_name])?;
    let base_sha = run_git(&["rev-parse", "HEAD"])?;

    std::fs::write(fork_dir.join("src/help.txt"), "status\n")?;
    run_git(&["add", "-A"])?;
    run_git(&["commit", "-qm", "fix: correct help typo"])?;
    let _first_sha = run_git(&["rev-parse", "HEAD"])?;

    std::fs::write(fork_dir.join("src/extra.txt"), "details\n")?;
    run_git(&["add", "-A"])?;
    run_git(&["commit", "-qm", "docs: add extra detail"])?;
    let second_sha = run_git(&["rev-parse", "HEAD"])?;

    run_git(&[
        "push",
        "--quiet",
        "origin",
        &format!("HEAD:refs/pull/{pr_number}/head"),
    ])?;

    // Also create a 3rd commit locally (NOT pushed yet) to simulate a post-adoption fork push.
    std::fs::write(fork_dir.join("src/later.txt"), "unadopted\n")?;
    run_git(&["add", "-A"])?;
    run_git(&["commit", "-qm", "feat: later fork commit"])?;
    let third_sha = run_git(&["rev-parse", "HEAD"])?;

    Ok((base_sha, second_sha, third_sha))
}

// spec: project/instrukt/spec/feature/runner/contributor-pull-requests UC-CPR1
#[test]
fn outside_pr_failing_mechanical_bar_fails_required_check_and_reaches_no_model() -> Result<()> {
    let fx = IntakeFixture::opted_in(false)?;
    let head = "1".repeat(40);
    let pr = fx.seed_outside_pr(
        "fork-bad",
        &head,
        "Fix\u{202E}typo",
        "## Problem\nFixes #99\n",
        vec![json!({
            "filename": ".github/workflows/ci.yml",
            "status": "modified",
            "additions": 3,
            "deletions": 1,
            "patch": "@@ -1 +1 @@\n+run: echo bad\n"
        })],
    )?;

    fx.tick();

    // Required check failed on this head and linked to a findings comment.
    let statuses = fx.github.statuses(REPOSITORY, &head)?;
    let bar = statuses
        .iter()
        .find(|s| s["context"] == "instrukt/contributor-bar")
        .ok_or_else(|| anyhow!("instrukt/contributor-bar status must be published"))?;
    assert_eq!(bar["state"], "failure");
    assert!(bar["target_url"].as_str().is_some_and(|u| !u.is_empty()));

    // Findings comment names every unmet requirement.
    let comments = fx.github.comments(REPOSITORY, pr)?;
    assert_eq!(comments.len(), 1);
    let comment_body = comments[0]["body"]
        .as_str()
        .ok_or_else(|| anyhow!("comment body missing"))?;
    assert!(comment_body.contains("Missing or empty required PR-template heading(s)"));
    assert!(comment_body.contains(".github/workflows/ci.yml"));
    assert!(comment_body.contains("U+202E"));

    // Zero model calls, zero owner alerts, zero todos created.
    assert!(
        fx.llm.requests()?.is_empty(),
        "mechanically failing PR must reach no model"
    );
    assert!(
        !fx.notify_log.exists(),
        "mechanically failing PR must stay silent to owners"
    );
    let list_out = fx
        .env
        .run(fx.repo.path(), ["todo", "list"])
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(
        !String::from_utf8(list_out)?.contains("pr-"),
        "no todo may be created for a failing outside PR"
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/contributor-pull-requests UC-CPR2
#[test]
fn outside_pr_passing_mechanical_bar_is_screened_assessed_and_put_to_owner() -> Result<()> {
    let fx = IntakeFixture::opted_in(false)?;
    let head = "2".repeat(40);
    let pr = fx.seed_outside_pr(
        "fork-good",
        &head,
        "Fix typo in help output",
        VALID_PR_BODY,
        vec![json!({
            "filename": "src/help.txt",
            "status": "modified",
            "additions": 1,
            "deletions": 1,
            "patch": "@@ -1 +1 @@\n-stauts\n+status\n"
        })],
    )?;

    fx.tick();

    // Required check passed.
    let statuses = fx.github.statuses(REPOSITORY, &head)?;
    let bar = statuses
        .iter()
        .find(|s| s["context"] == "instrukt/contributor-bar")
        .ok_or_else(|| anyhow!("instrukt/contributor-bar status must be published"))?;
    assert_eq!(bar["state"], "success");

    // 2 screening checks + 1 capability-free assessment call, all tool-less.
    let llm_reqs = fx.llm.requests()?;
    assert_eq!(
        llm_reqs.len(),
        3,
        "expected 2 screening checks + 1 assessment"
    );
    for req in &llm_reqs {
        assert!(
            req.get("tools").is_none(),
            "screening and assessment calls must omit tools"
        );
    }

    // Owner alert fired with reference (and zero raw prose).
    let notify = std::fs::read_to_string(&fx.notify_log)?;
    assert!(notify.contains(&format!("outside-pr:demo/{pr}:")));

    // Private assessment is NOT leaked onto public PR comments.
    assert!(
        fx.github.comments(REPOSITORY, pr)?.is_empty(),
        "private assessment must never be posted publicly on the outside PR"
    );

    // Owner inspects private assessment via CLI.
    let show_out = fx
        .env
        .run(
            fx.repo.path(),
            ["review", "outside", "show", &pr.to_string()],
        )
        .success();
    let stdout = String::from_utf8(show_out.get_output().stdout.clone())?;
    assert!(stdout.contains(&head));
    assert!(stdout.contains("Fixes a concrete typo in CLI help output."));
    assert!(stdout.contains("Recommendation: adopt"));
    assert!(stdout.contains("advisory only, never a safety guarantee"));

    // Idempotent across another tick: zero extra model calls.
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(35);
    fx.tick_at(later);
    assert_eq!(
        fx.llm.requests()?.len(),
        3,
        "already assessed head must not re-run screening or assessment"
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/contributor-pull-requests UC-CPR3
#[test]
fn owner_adopts_exact_outside_pr_head_into_todo_ignores_later_fork_pushes_and_closes_on_delivery()
-> Result<()> {
    let fx = IntakeFixture::opted_in(false)?;
    // Reserve PR #1 first with a placeholder SHA, then push 2 real contributor commits
    // to refs/pull/1/head on the bare origin remote and point FakeGitHub to the exact SHA.
    let pr = 1u64;
    let (canonical_base, decided_head, later_fork_head) =
        push_fork_commits(&fx.env, &fx.origin, pr, "contrib-fix")?;

    let seeded = fx.seed_outside_pr(
        "contrib-fix",
        &decided_head,
        "Fix help typo",
        VALID_PR_BODY,
        vec![
            json!({
                "filename": "src/help.txt",
                "status": "modified",
                "additions": 1,
                "deletions": 1,
                "patch": "@@ -1 +1 @@\n-stauts\n+status\n"
            }),
            json!({
                "filename": "src/extra.txt",
                "status": "added",
                "additions": 1,
                "deletions": 0,
                "patch": "@@ -0,0 +1 @@\n+details\n"
            }),
        ],
    )?;
    assert_eq!(seeded, pr);

    // Observe, pass Stage 1, screen, and assess decided_head.
    fx.tick();
    assert_eq!(fx.llm.requests()?.len(), 3);

    // Adopt exact decided_head into a tracked `change` todo.
    let adopt_out = fx
        .env
        .run(
            fx.repo.path(),
            [
                "review",
                "outside",
                "adopt",
                &pr.to_string(),
                "--head",
                &decided_head,
                "--slug",
                "pr-fix-help-typo",
                "--actor",
                "owner-alice",
            ],
        )
        .success();
    let adopt_stdout = String::from_utf8(adopt_out.get_output().stdout.clone())?;
    assert!(adopt_stdout.contains("pr-fix-help-typo"));
    assert!(adopt_stdout.contains(&canonical_base));

    // Outside PR stays open with continuation link noting later fork pushes reach nothing.
    let issue_after_adopt = fx
        .github
        .issue(REPOSITORY, pr)?
        .ok_or_else(|| anyhow!("missing outside PR issue"))?;
    assert_eq!(issue_after_adopt["state"], "open");
    let comments = fx.github.comments(REPOSITORY, pr)?;
    assert!(comments.iter().any(|c| {
        let b = c["body"].as_str().unwrap_or_default();
        b.contains("pr-fix-help-typo") && b.contains("later pushes to this fork reach nothing")
    }));

    // Isolated ref points to exact decided_head and preserves Alice Contributor's 2 commits.
    let ref_tip = fx
        .repo
        .git(["rev-parse", &format!("refs/instrukt/adopted-pr/{pr}")]);
    assert_eq!(ref_tip.trim(), decided_head);
    let authors = fx.repo.git([
        "log",
        "--format=%an <%ae>",
        &format!("{canonical_base}..{decided_head}"),
    ]);
    let author_lines: Vec<&str> = authors.lines().collect();
    assert_eq!(
        author_lines,
        vec![
            "Alice Contributor <alice@example.org>",
            "Alice Contributor <alice@example.org>",
        ]
    );

    // Contributor pushes a newer head `later_fork_head` AFTER adoption:
    // re-running tick triggers ZERO new checks, ZERO screening/assessment calls,
    // and ZERO second adoption.
    let fork_dir = fx.env.path("fork-contrib-fix");
    let push_later = std::process::Command::new("git")
        .current_dir(&fork_dir)
        .args([
            "push",
            "--quiet",
            "--force",
            "origin",
            &format!("{later_fork_head}:refs/pull/{pr}/head"),
        ])
        .output()?;
    assert!(push_later.status.success());
    fx.github
        .set_branch(REPOSITORY, "contrib-fix", &later_fork_head)?;

    let sweep = jiff::Timestamp::now() + jiff::SignedDuration::from_mins(35);
    fx.tick_at(sweep);
    assert_eq!(
        fx.llm.requests()?.len(),
        3,
        "later fork push after adoption must reach nothing"
    );
    assert!(
        fx.github.statuses(REPOSITORY, &later_fork_head)?.is_empty(),
        "later fork push after adoption must receive no contributor-bar status"
    );

    // Verify placement seam: `instrukt todo work pr-fix-help-typo` places the
    // todo starting from exact decided_head (NOT later_fork_head, NOT main)
    // while keeping review base at canonical_base!
    let placement_out = fx
        .env
        .run(fx.repo.path(), ["todo", "work", "pr-fix-help-typo"])
        .success();
    let placement_stdout = String::from_utf8(placement_out.get_output().stdout.clone())?;
    let placement_json: Value = serde_json::from_str(&placement_stdout)?;
    assert_eq!(
        placement_json["placement"]["from"],
        format!("refs/instrukt/adopted-pr/{pr}"),
        "workspace placement must start from isolated exact adopted ref"
    );
    assert_eq!(
        placement_json["placement"]["base"], canonical_base,
        "review base must stay at canonical merge base preceding the contribution"
    );
    assert!(
        !placement_stdout.contains(&later_fork_head),
        "later fork commit must never enter placement"
    );

    // Simulate delivery of the adopted todo to canonical `main` and run reflection:
    // outside PR #1 must be closed with a link to the delivered commit.
    let delivered_commit = fx.repo.head();
    let db_path = fx.env.instrukt_home().join("state/instrukt.db");
    let conn = instrukt_core::state_db::rusqlite::Connection::open(&db_path)?;
    conn.execute(
        "UPDATE todos
         SET status = 'delivered',
             delivered_commit = ?1,
             delivered_at = '2026-12-19T12:00:00Z',
             delivered_by = '{\"person\":\"integrator\"}'
         WHERE project = 'demo' AND slug = 'pr-fix-help-typo'",
        [&delivered_commit],
    )?;
    drop(conn);

    fx.tick_at(sweep + jiff::SignedDuration::from_mins(5));

    let issue_after_delivery = fx
        .github
        .issue(REPOSITORY, pr)?
        .ok_or_else(|| anyhow!("missing outside PR issue after delivery"))?;
    assert_eq!(
        issue_after_delivery["state"], "closed",
        "outside PR must close once the adopted todo delivers"
    );
    let final_comments = fx.github.comments(REPOSITORY, pr)?;
    assert!(final_comments.iter().any(|c| {
        let b = c["body"].as_str().unwrap_or_default();
        b.contains("Delivered via adopted todo `pr-fix-help-typo`")
            && b.contains(&delivered_commit[..12])
    }));
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/contributor-pull-requests UC-CPR4
#[test]
fn owner_declines_outside_pr_without_local_execution() -> Result<()> {
    let fx = IntakeFixture::opted_in(false)?;
    let head = "4".repeat(40);
    let pr = fx.seed_outside_pr(
        "fork-decline",
        &head,
        "Add unrelated feature",
        VALID_PR_BODY,
        vec![json!({
            "filename": "src/help.txt",
            "status": "modified",
            "additions": 1,
            "deletions": 1,
            "patch": "@@ -1 +1 @@\n-stauts\n+status\n"
        })],
    )?;

    fx.tick();

    fx.env
        .run(
            fx.repo.path(),
            [
                "review",
                "outside",
                "decline",
                &pr.to_string(),
                "--head",
                &head,
                "--reason",
                "Out of project scope",
                "--actor",
                "owner-alice",
            ],
        )
        .success();

    let issue = fx
        .github
        .issue(REPOSITORY, pr)?
        .ok_or_else(|| anyhow!("missing declined PR issue"))?;
    assert_eq!(issue["state"], "closed");
    let comments = fx.github.comments(REPOSITORY, pr)?;
    assert!(comments.iter().any(|c| {
        let b = c["body"].as_str().unwrap_or_default();
        b.contains("Declined by project owner `owner-alice`") && b.contains("Out of project scope")
    }));

    // Zero todos created and zero local git ref fetched.
    let list_out = fx
        .env
        .run(fx.repo.path(), ["todo", "list"])
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(!String::from_utf8(list_out)?.contains("pr-"));
    let ref_check = std::process::Command::new("git")
        .current_dir(fx.repo.path())
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/instrukt/adopted-pr/{pr}"),
        ])
        .status()?;
    assert!(
        !ref_check.success(),
        "declining an outside PR must never fetch its commits locally"
    );
    Ok(())
}
