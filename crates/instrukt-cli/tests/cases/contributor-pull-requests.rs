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

        // Grant required permissions to the reviewer App (project/author Apps
        // use FakeGitHub's full default installation permissions).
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

    fn tick_at(&mut self, when: jiff::Timestamp) {
        self.env.set_env("INSTRUKT_NOW", &when.to_string());
        let run = self.env.run(self.env.home(), ["tick"]);
        self.env.remove_env("INSTRUKT_NOW");
        let output = run.get_output();
        assert!(
            output.status.success(),
            "tick_at({when}) failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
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
    let mut fx = IntakeFixture::opted_in(false)?;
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

    // Owner alert delivered via retained `operator-alert` consumer with reference
    // carrying exact head SHA (zero raw prose) and `notified_at` recorded only
    // after confirmed delivery.
    let notify = std::fs::read_to_string(&fx.notify_log)?;
    assert!(
        notify.contains(&format!("outside-pr:demo/{pr}:{head}:")),
        "expected retained operator-alert delivery for exact head, got: {notify}"
    );
    let db_path = fx.env.instrukt_home().join("state/instrukt.db");
    let conn = instrukt_core::state_db::rusqlite::Connection::open(&db_path)?;
    let notified_at: Option<String> = conn.query_row(
        "SELECT notified_at FROM outside_pull_requests
         WHERE project = 'demo' AND pr_number = ?1 AND head_sha = ?2",
        instrukt_core::state_db::rusqlite::params![pr as i64, head],
        |r| r.get(0),
    )?;
    assert!(
        notified_at.is_some(),
        "notified_at must be set after confirmed operator-alert delivery"
    );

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

    // Idle round between sweeps (nothing changed): ZERO GitHub API calls and
    // ZERO model calls.
    let idle_before = fx.github.requests()?.len();
    let idle_time = jiff::Timestamp::now() + jiff::SignedDuration::from_secs(60);
    fx.tick_at(idle_time);
    let all_after_idle = fx.github.requests()?;
    let idle_delta = &all_after_idle[idle_before..];
    assert!(
        idle_delta.is_empty(),
        "idle round with assessed open outside PR must make zero GitHub calls, got: {idle_delta:#?}"
    );
    assert_eq!(
        fx.llm.requests()?.len(),
        3,
        "idle round must make zero model calls"
    );

    // A superseded historical head whose assessment was deferred must NOT keep
    // GitHub work owed on subsequent idle rounds.
    let stale_head = "9".repeat(40);
    conn.execute(
        "INSERT INTO outside_pull_requests (
             project, pr_number, head_sha, proposal_digest, stage1_status,
             status_published_digest, updated_at
         ) VALUES ('demo', ?1, ?2, 'stale-digest', 'passed', 'stale-digest', '2026-12-19T00:00:00Z')",
        instrukt_core::state_db::rusqlite::params![pr as i64, stale_head],
    )?;
    drop(conn);
    let after_stale_before = fx.github.requests()?.len();
    fx.tick_at(idle_time + jiff::SignedDuration::from_secs(60));
    assert_eq!(
        fx.github.requests()?.len(),
        after_stale_before,
        "superseded deferred head must not keep GitHub work owed on idle rounds"
    );

    // Idempotent across a periodic sweep: zero extra model calls.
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
    let mut fx = IntakeFixture::opted_in(false)?;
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

    // Adopt exact decided_head into a tracked `change` todo WITHOUT `--actor`
    // while USER is set to a machine-local username: verify neither `$USER` nor
    // private tool-less assessment prose leaks into the todo `input` or GitHub.
    let adopt_out = fx
        .env
        .instrukt(fx.repo.path())
        .env("USER", "secret-machine-user")
        .args([
            "review",
            "outside",
            "adopt",
            &pr.to_string(),
            "--head",
            &decided_head,
            "--slug",
            "pr-fix-help-typo",
        ])
        .assert()
        .success();
    let adopt_stdout = String::from_utf8(adopt_out.get_output().stdout.clone())?;
    assert!(adopt_stdout.contains("pr-fix-help-typo"));
    assert!(adopt_stdout.contains(&canonical_base));

    let todo_input_out = fx
        .env
        .run(
            fx.repo.path(),
            ["todo", "artifacts", "read", "pr-fix-help-typo", "input"],
        )
        .success();
    let todo_input = String::from_utf8(todo_input_out.get_output().stdout.clone())?;
    assert!(
        !todo_input.contains("secret-machine-user"),
        "adopted todo input must never leak OS username from $USER: {todo_input}"
    );
    assert!(
        !todo_input.contains("Fixes a concrete typo in CLI help output."),
        "adopted todo input must never embed private tool-less assessment prose: {todo_input}"
    );
    assert!(
        !todo_input.contains("Advisory summary"),
        "adopted todo input must omit advisory summary section: {todo_input}"
    );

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

    // Declining without `--actor` while `$USER` is set must never publish the
    // machine-local OS username on GitHub or locally.
    fx.env
        .instrukt(fx.repo.path())
        .env("USER", "secret-machine-user")
        .args([
            "review",
            "outside",
            "decline",
            &pr.to_string(),
            "--head",
            &head,
            "--reason",
            "Out of project scope",
        ])
        .assert()
        .success();

    let issue = fx
        .github
        .issue(REPOSITORY, pr)?
        .ok_or_else(|| anyhow!("missing declined PR issue"))?;
    assert_eq!(issue["state"], "closed");
    let comments = fx.github.comments(REPOSITORY, pr)?;
    assert!(comments.iter().any(|c| {
        let b = c["body"].as_str().unwrap_or_default();
        b.contains("Declined by a project owner: Out of project scope")
            && !b.contains("secret-machine-user")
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

#[test]
fn owner_alert_retries_on_failure_and_surfaces_in_events_status_when_notify_unset() -> Result<()> {
    let mut fx = IntakeFixture::opted_in(false)?;
    let global_path = fx.env.instrukt_home().join("instrukt.yaml");
    let original_global = std::fs::read_to_string(&global_path)?;
    // Strip the `notify:` block so `runner.notify` is unset (`RuntimeDefault`).
    let unset_global: String = original_global
        .lines()
        .filter(|line| !line.contains("notify:") && !line.contains("sh -c 'printf"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(&global_path, &unset_global)?;

    let head = "5".repeat(40);
    let pr = fx.seed_outside_pr(
        "fork-alert-retry",
        &head,
        "Fix alert retry path",
        VALID_PR_BODY,
        vec![json!({
            "filename": "src/help.txt",
            "status": "modified",
            "additions": 1,
            "deletions": 1,
            "patch": "@@ -1 +1 @@\n-stauts\n+status\n"
        })],
    )?;

    // 1. With `runner.notify` unset: assessed PR is NOT marked notified and
    //    surfaces in `instrukt events status --json` with its inspection door.
    fx.tick();
    let db_path = fx.env.instrukt_home().join("state/instrukt.db");
    let read_notified = || -> Result<Option<String>> {
        let conn = instrukt_core::state_db::rusqlite::Connection::open(&db_path)?;
        let val: Option<String> = conn.query_row(
            "SELECT notified_at FROM outside_pull_requests
             WHERE project = 'demo' AND pr_number = ?1 AND head_sha = ?2",
            instrukt_core::state_db::rusqlite::params![pr as i64, head],
            |r| r.get(0),
        )?;
        Ok(val)
    };
    assert!(
        read_notified()?.is_none(),
        "unconfigured runner.notify must not mark outside PR as notified"
    );
    let status_out = fx
        .env
        .run(fx.env.home(), ["events", "status", "--json"])
        .success();
    let status_json: Value = serde_json::from_slice(&status_out.get_output().stdout)?;
    let pending = status_json["outside_pull_requests"]
        .as_array()
        .ok_or_else(|| anyhow!("missing outside_pull_requests in events status"))?;
    assert!(
        pending.iter().any(|row| {
            row["pr_number"] == pr
                && row["head_sha"] == head
                && row["notified"] == false
                && row["door"] == format!("instrukt review outside show {pr}")
        }),
        "events status must surface pending assessed outside PR: {status_json}"
    );

    // 2. Configure a failing `runner.notify` command (`false`): delivery fails,
    //    so `notified_at` MUST stay NULL and the alert is NOT silently dropped.
    let failing_global = unset_global.replace("runner:\n", "runner:\n  notify: \"false\"\n");
    std::fs::write(&global_path, &failing_global)?;
    let t1 = jiff::Timestamp::now() + jiff::SignedDuration::from_secs(30);
    fx.tick_at(t1);
    assert!(
        read_notified()?.is_none(),
        "failed runner.notify delivery must not mark outside PR as notified"
    );

    // 3. Restore working `runner.notify`: retained `operator-alert` consumer
    //    retries the pending occurrence, delivers it, and records `notified_at`.
    std::fs::write(&global_path, &original_global)?;
    let t2 = t1 + jiff::SignedDuration::from_secs(60);
    fx.tick_at(t2);
    assert!(
        read_notified()?.is_some(),
        "successful retry through operator-alert must record notified_at"
    );
    let notify = std::fs::read_to_string(&fx.notify_log)?;
    assert!(
        notify.contains(&format!("outside-pr:demo/{pr}:{head}:")),
        "retried delivery must reach configured runner.notify: {notify}"
    );

    // 4. Superseded head B drops old head A from `events status`, and declining
    //    or closing PR drops it completely so stale heads never accumulate.
    let head_b = "8".repeat(40);
    fx.github
        .set_branch(REPOSITORY, "fork-alert-retry", &head_b)?;
    let t3 = t2 + jiff::SignedDuration::from_mins(35);
    fx.tick_at(t3);
    let status_b_out = fx
        .env
        .run(fx.env.home(), ["events", "status", "--json"])
        .success();
    let status_b: Value = serde_json::from_slice(&status_b_out.get_output().stdout)?;
    let pending_b = status_b["outside_pull_requests"]
        .as_array()
        .ok_or_else(|| anyhow!("missing outside_pull_requests after head B"))?;
    assert_eq!(
        pending_b.len(),
        1,
        "events status must list only current head B, not superseded head A: {pending_b:?}"
    );
    assert_eq!(pending_b[0]["head_sha"], head_b);

    // Declining PR at head B removes it completely from `events status`.
    fx.env
        .run(
            fx.repo.path(),
            [
                "review",
                "outside",
                "decline",
                &pr.to_string(),
                "--head",
                &head_b,
            ],
        )
        .success();
    let status_closed_out = fx
        .env
        .run(fx.env.home(), ["events", "status", "--json"])
        .success();
    let status_closed: Value = serde_json::from_slice(&status_closed_out.get_output().stdout)?;
    let pending_closed = status_closed["outside_pull_requests"]
        .as_array()
        .ok_or_else(|| anyhow!("missing outside_pull_requests after decline"))?;
    assert!(
        pending_closed.is_empty(),
        "declined PR must not remain pending in events status: {pending_closed:?}"
    );

    // 5. A PR closed by the contributor without an owner decision must also
    //    disappear from `events status` once observed closed.
    let head_c = "c".repeat(40);
    let pr2 = fx.seed_outside_pr(
        "fork-contributor-closed",
        &head_c,
        "Contributor closes this PR",
        VALID_PR_BODY,
        vec![json!({
            "filename": "src/help.txt",
            "status": "modified",
            "additions": 1,
            "deletions": 1,
            "patch": "@@ -1 +1 @@\n-stauts\n+status\n"
        })],
    )?;
    let t4 = t3 + jiff::SignedDuration::from_mins(35);
    fx.tick_at(t4);
    fx.github
        .edit_issue(REPOSITORY, pr2, |issue| issue.closed = true)?;
    let t5 = t4 + jiff::SignedDuration::from_mins(35);
    fx.tick_at(t5);
    let status_after_close_out = fx
        .env
        .run(fx.env.home(), ["events", "status", "--json"])
        .success();
    let status_after_close: Value =
        serde_json::from_slice(&status_after_close_out.get_output().stdout)?;
    let pending_after_close = status_after_close["outside_pull_requests"]
        .as_array()
        .ok_or_else(|| anyhow!("missing outside_pull_requests after contributor close"))?;
    assert!(
        pending_after_close.is_empty(),
        "contributor-closed PR must not remain pending in events status: {pending_after_close:?}"
    );
    Ok(())
}

#[test]
fn contributor_intake_withheld_when_todos_module_not_admitted() -> Result<()> {
    let fx = IntakeFixture::opted_in(false)?;
    // Rewrite project layer so `review.automatic: true` and
    // `review.contributor_intake: true` are set while `modules.todos: false`.
    fx.repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\ngithub: {{repository: {REPOSITORY}}}\nreview: {{automatic: true, contributor_intake: true}}\n"
        ),
    );
    fx.repo
        .commit("config: disable modules.todos while contributor_intake is true");

    // Configuration validation must report the missing prerequisite.
    let validate = fx.env.run(fx.repo.path(), ["config", "validate"]).failure();
    let validate_err = String::from_utf8(validate.get_output().stderr.clone())?;
    let validate_out = String::from_utf8(validate.get_output().stdout.clone())?;
    let combined = format!("{validate_out}\n{validate_err}");
    assert!(
        combined.contains("review.contributor_intake"),
        "config validate must report finding at review.contributor_intake: {combined}"
    );

    // Runner tick must withhold intake: zero statuses, zero comments, zero model calls.
    let head = "6".repeat(40);
    let pr = fx.seed_outside_pr(
        "fork-withheld",
        &head,
        "Withheld intake test",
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
    assert!(
        fx.github.statuses(REPOSITORY, &head)?.is_empty(),
        "withheld contributor_intake must post zero commit statuses"
    );
    assert!(
        fx.github.comments(REPOSITORY, pr)?.is_empty(),
        "withheld contributor_intake must post zero PR comments"
    );
    assert!(
        fx.llm.requests()?.is_empty(),
        "withheld contributor_intake must make zero model calls"
    );
    Ok(())
}

#[test]
fn github_comment_owner_commands_enforce_standing_history_head_and_timestamp() -> Result<()> {
    let mut fx = IntakeFixture::opted_in(false)?;
    fx.github
        .set_collaborator_permission(REPOSITORY, "owner-alice", "admin")?;
    fx.github
        .set_collaborator_permission(REPOSITORY, "stranger", "none")?;
    fx.github
        .set_collaborator_permission(REPOSITORY, "dependabot[bot]", "none")?;

    let pr = 1u64;
    let (_canonical_base, decided_head, _later_head) =
        push_fork_commits(&fx.env, &fx.origin, pr, "comment-adopt")?;
    let seeded = fx.seed_outside_pr(
        "comment-adopt",
        &decided_head,
        "Fix help via comment adopt",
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

    // Seed a PRE-ASSESSMENT owner command (created at wall-clock `now`) before
    // running Stage 1–3 at `now + 120s`, so `assessed_at` is strictly later.
    fx.github.seed_comment(
        REPOSITORY,
        pr,
        "owner-alice",
        "OWNER",
        &format!("@instruktai-author adopt {decided_head}"),
    )?;
    let assess_time = jiff::Timestamp::now() + jiff::SignedDuration::from_secs(120);
    fx.tick_at(assess_time);
    let list_after_pre = String::from_utf8(
        fx.env
            .run(fx.repo.path(), ["todo", "list"])
            .success()
            .get_output()
            .stdout
            .clone(),
    )?;
    assert!(
        !list_after_pre.contains("pr-"),
        "pre-assessment owner comment must be refused"
    );

    // Move `assessed_at` into the past so newly seeded comments are strictly
    // post-assessment, then test every remaining security refusal:
    let db_path = fx.env.instrukt_home().join("state/instrukt.db");
    let conn = instrukt_core::state_db::rusqlite::Connection::open(&db_path)?;
    conn.execute(
        "UPDATE outside_pull_requests SET assessed_at = '2020-01-01T00:00:00Z'
         WHERE project = 'demo' AND pr_number = ?1 AND head_sha = ?2",
        instrukt_core::state_db::rusqlite::params![pr as i64, decided_head],
    )?;
    drop(conn);
    // Delete the pre-assessment comment so only the post-assessment refusal
    // comments below are under test.
    let initial_comments = fx.github.comments(REPOSITORY, pr)?;
    for c in initial_comments {
        if let Some(id) = c["id"].as_u64() {
            fx.github.delete_comment(REPOSITORY, id)?;
        }
    }

    // Refusal 1: non-owner author.
    fx.github.seed_comment(
        REPOSITORY,
        pr,
        "stranger",
        "FIRST_TIME_CONTRIBUTOR",
        &format!("@instruktai-author adopt {decided_head}"),
    )?;
    // Refusal 2: owner comment subsequently edited by a non-owner.
    let edited_id = fx.github.seed_comment(
        REPOSITORY,
        pr,
        "owner-alice",
        "OWNER",
        "Looks interesting, checking...",
    )?;
    fx.github.edit_comment_as(
        REPOSITORY,
        edited_id,
        Some("stranger"),
        &format!("@instruktai-author adopt {decided_head}"),
    )?;
    // Refusal 3: bot author.
    fx.github.seed_comment(
        REPOSITORY,
        pr,
        "dependabot[bot]",
        "NONE",
        &format!("@instruktai-author adopt {decided_head}"),
    )?;
    // Refusal 4: owner comment naming a different head SHA.
    let wrong_sha = "f".repeat(40);
    fx.github.seed_comment(
        REPOSITORY,
        pr,
        "owner-alice",
        "OWNER",
        &format!("@instruktai-author adopt {wrong_sha}"),
    )?;

    // Sweep to scan comments: ALL four invalid commands must be refused!
    let sweep1 = assess_time + jiff::SignedDuration::from_mins(35);
    fx.tick_at(sweep1);
    let list_after_refusals = String::from_utf8(
        fx.env
            .run(fx.repo.path(), ["todo", "list"])
            .success()
            .get_output()
            .stdout
            .clone(),
    )?;
    assert!(
        !list_after_refusals.contains("pr-"),
        "non-owner, non-owner-edited, bot, and wrong-SHA commands must all be refused"
    );

    // Positive A: verified owner posts exact-head adopt command after assessment
    // (including a mention-only first line to verify multi-line parsing).
    fx.github.seed_comment(
        REPOSITORY,
        pr,
        "owner-alice",
        "OWNER",
        &format!("cc @instruktai-author\n@instruktai-author adopt {decided_head}"),
    )?;
    let sweep2 = sweep1 + jiff::SignedDuration::from_mins(35);
    fx.tick_at(sweep2);
    let list_after_adopt = String::from_utf8(
        fx.env
            .run(fx.repo.path(), ["todo", "list"])
            .success()
            .get_output()
            .stdout
            .clone(),
    )?;
    assert!(
        list_after_adopt.contains("pr-1-"),
        "owner-verified GitHub comment adopt must create tracked change todo: {list_after_adopt}"
    );
    let ref_tip = fx
        .repo
        .git(["rev-parse", &format!("refs/instrukt/adopted-pr/{pr}")]);
    assert_eq!(ref_tip.trim(), decided_head);

    // Positive B: on a second outside PR, owner-verified GitHub comment decline
    // closes the PR with reason and creates zero todo or local git ref.
    let head2 = "7".repeat(40);
    let pr2 = fx.seed_outside_pr(
        "comment-decline",
        &head2,
        "Unwanted proposal",
        VALID_PR_BODY,
        vec![json!({
            "filename": "src/help.txt",
            "status": "modified",
            "additions": 1,
            "deletions": 1,
            "patch": "@@ -1 +1 @@\n-stauts\n+status\n"
        })],
    )?;
    let sweep3 = sweep2 + jiff::SignedDuration::from_mins(35);
    fx.tick_at(sweep3);
    let conn = instrukt_core::state_db::rusqlite::Connection::open(&db_path)?;
    conn.execute(
        "UPDATE outside_pull_requests SET assessed_at = '2020-01-01T00:00:00Z'
         WHERE project = 'demo' AND pr_number = ?1 AND head_sha = ?2",
        instrukt_core::state_db::rusqlite::params![pr2 as i64, head2],
    )?;
    drop(conn);
    fx.github.seed_comment(
        REPOSITORY,
        pr2,
        "owner-alice",
        "OWNER",
        &format!("@instruktai-author decline {head2} Out of scope"),
    )?;
    let sweep4 = sweep3 + jiff::SignedDuration::from_mins(35);
    fx.tick_at(sweep4);
    let issue2 = fx
        .github
        .issue(REPOSITORY, pr2)?
        .ok_or_else(|| anyhow!("missing declined PR #2"))?;
    assert_eq!(
        issue2["state"], "closed",
        "owner-verified GitHub comment decline must close outside PR"
    );
    let comments2 = fx.github.comments(REPOSITORY, pr2)?;
    assert!(comments2.iter().any(|c| {
        let b = c["body"].as_str().unwrap_or_default();
        b.contains("Declined by project owner `owner-alice`: Out of scope")
    }));
    Ok(())
}
