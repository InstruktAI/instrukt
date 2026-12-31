//! `project/instrukt/spec/feature/runner/pull-request-review`: the current
//! head of every ready pull request from a project's trusted authors is
//! reviewed independently on instrukt's own initiative. The runner's tick
//! observes the fake GitHub's pull requests and asks for each owed review;
//! the review procedure's session starts on the fake runtime.
#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::common::TestEnv;
use crate::common::github::{FakeGitHub, PullSeed};
use crate::fixtures::documented::{project as docs_project, snippet, sync};
use crate::fixtures::reviewed::{REPOSITORY, REVIEWER_APP, Reviewed};
use crate::fixtures::runtime::{FakeRuntime, global_layer_with};

// spec: project/instrukt/spec/feature/runner/pull-request-review UC-RV1
#[test]
fn a_ready_pull_request_head_is_reviewed_once_and_each_new_head_in_its_own_right() {
    let mut project = Reviewed::opted_in();
    let first = project.push("feature", "one.txt");
    project.open("feature", false);
    let drafted = project.push("sketch", "draft.txt");
    let sketch = project.open("sketch", true);

    project.tick();
    assert_eq!(
        project.rt.started_count(),
        1,
        "the ready pull request's head is reviewed; the draft is not"
    );

    project
        .record(&project.rt.native_id("s1"), &first, "approve")
        .success();
    project.rt.consume("s1");
    project.rt.set_status("s1", "ended ok");
    // Well past any wait before a commit is asked for again: the turn that
    // received the request has ended, and the head is observed again.
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(5);
    project.tick_at(later);
    assert_eq!(
        (project.rt.started_count(), project.rt.sent_count("s1")),
        (1, 0),
        "observing the reviewed head again starts no second review"
    );

    // The next look finds a fix on the one and the other marked ready.
    let fix = project.push("feature", "two.txt");
    project
        .github
        .set_pull_draft(REPOSITORY, sketch, false)
        .unwrap();
    project.tick_at(later + jiff::SignedDuration::from_mins(31));
    let asked: std::collections::BTreeSet<String> = logged_heads(&project, "runner.review_needed");
    assert_eq!(asked, [first, fix, drafted].into_iter().collect());
    assert_eq!(
        project.rt.started_count() + project.rt.sent_count("s1"),
        3,
        "the new head and the pull request that is ready now are each reviewed"
    );
}

/// The commits whose event `name` names as its head.
fn logged_heads(project: &Reviewed, name: &str) -> std::collections::BTreeSet<String> {
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let mut heads = db
        .prepare("SELECT json_extract(payload, '$.head') FROM events WHERE name = ?1")
        .unwrap();
    heads
        .query_map([name], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The project layer's revision, as `instrukt config get --revision` prints
/// it.
fn revision(project: &Reviewed) -> String {
    let out = project
        .env
        .run(project.root(), ["config", "get", "--revision"])
        .success();
    String::from_utf8(out.get_output().stdout.clone())
        .unwrap()
        .trim()
        .to_owned()
}

/// Switches automatic review on through `instrukt config patch`.
fn opt_in(project: &Reviewed) -> assert_cmd::assert::Assert {
    project
        .env
        .instrukt(project.root())
        .args([
            "config",
            "patch",
            "--revision",
            &revision(project),
            "--yaml",
            "review: {automatic: true}",
        ])
        .assert()
}

// spec: project/instrukt/spec/feature/runner/pull-request-review UC-RV2
#[test]
fn opting_in_is_admitted_with_a_publishing_reviewer_and_refused_without_one() {
    let project = Reviewed::new();
    project.push("feature", "one.txt");
    project.open("feature", false);
    project.grant_reviewer(false);

    let refused = opt_in(&project).failure();
    let stderr = String::from_utf8(refused.get_output().stderr.clone()).unwrap();
    insta::assert_snapshot!(
        "opting-in-without-commit-status-write",
        stderr.replace(project.root().to_str().unwrap(), "[ROOT]")
    );

    project.grant_reviewer(true);
    opt_in(&project).success();
    project.repo.commit("config: opt in to automatic review");
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        1,
        "the project's pull requests are observed once the setting is admitted"
    );
}

// spec: project/instrukt/spec/feature/runner/pull-request-review UC-RV3
#[test]
fn outside_contributions_and_dependency_updates_start_no_review() {
    let project = Reviewed::opted_in();
    let pull = |head: &str, login: &str, association: &str, fork: Option<&str>| {
        project.push(head, &format!("{head}.txt"));
        project
            .github
            .seed_pull(
                REPOSITORY,
                crate::common::github::PullSeed {
                    title: format!("Change {head}"),
                    head: head.to_owned(),
                    base: "main".into(),
                    draft: false,
                    login: Some(login.to_owned()),
                    association: Some(association.to_owned()),
                    fork: fork.map(str::to_owned),
                },
            )
            .unwrap();
    };
    pull("from-fork", "dev", "MEMBER", Some("stranger/demo"));
    pull("outside", "passer-by", "CONTRIBUTOR", None);
    pull("deps", "renovate[bot]", "NONE", None);

    project.tick();

    assert_eq!(project.rt.started_count(), 0, "no review is started");
}

/// The project `docs_name` holding the procedures a company's knowledge
/// proposals pass: the review of a head and the standing integrator.
fn proposal_procedures(env: &TestEnv, docs_name: &str) -> crate::common::Repo {
    docs_project(
        env,
        docs_name,
        &[
            (
                "instrukt.yaml",
                format!(
                    "schema_version: {}\nproject: {docs_name}\nmodules: {{todos: false}}\n",
                    instrukt_core::config::PROJECT_SCHEMA_VERSION
                ),
            ),
            (
                "docs/domain/sdlc/procedure/lifecycle/work/review-commits.md",
                snippet(
                    "procedure",
                    "Review Commits",
                    "Review a committed head independently and record the verdict.",
                    "role: commit-reviewer\nsubscriptions:\n  - runner.review_needed\nsubscription_home: project\nsubscription_identity: subject\nsubscription_attendance: unattended\n",
                    &[],
                    "Review the head.\n",
                ),
            ),
            (
                "docs/domain/sdlc/procedure/lifecycle/integrate.md",
                snippet(
                    "procedure",
                    "Integrate",
                    "Integrate exact approved candidates.",
                    "role: integrator\nsubscription_home: project\ninterruptible: false\nsubscriptions:\n  - runner.proposal_approved\n",
                    &[],
                    "Integrate.\n",
                ),
            ),
        ],
    )
}

fn setup_company_review_env(
    repo: &str,
    docs_name: &str,
    with_company_yaml: bool,
) -> (
    TestEnv,
    FakeGitHub,
    FakeRuntime,
    crate::common::Repo,
    String,
) {
    let mut env = TestEnv::new();
    let github = crate::common::github::start();
    github.add_repo(repo).unwrap();
    let rt = FakeRuntime::new(&env, "rt", false);
    global_layer_with(&env, "history: false", &[&rt], "ticks: off\n");
    env.configure_github(&github);
    env.set_env("GITHUB_TOKEN", "test-token");
    github
        .set_installation_permissions(
            REVIEWER_APP,
            serde_json::json!({
                "contents": "read",
                "pull_requests": "write",
                "statuses": "write",
                "issues": "write",
                "checks": "read"
            }),
        )
        .unwrap();

    let docs = proposal_procedures(&env, docs_name);
    sync(&env, &docs);

    let company = env.git_repo("company-acme");
    let project_yaml = format!(
        "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\nreview: {{automatic: true}}\ngithub: {{repository: {repo}}}\n",
        instrukt_core::config::PROJECT_SCHEMA_VERSION
    );
    company.write("instrukt.yaml", &project_yaml);
    if with_company_yaml {
        let company_yaml = format!(
            "schema_version: {}\ncompany: company-acme\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        );
        company.write("company.yaml", &company_yaml);
    }
    company.write(
        "docs/project/index.yaml",
        "compression: off\nexpanded: [project/company-acme/concept/company]\n",
    );
    company.write(
        "docs/project/concept/company.md",
        "---\ndescription: Who Acme is.\n---\n\n# Company — Concept\n\n## What\n\nAcme builds bicycles.\n\n## Why\n\nShared context.\n",
    );
    company.commit("feat: initialize company repository");
    env.run(company.path(), ["sync"]).success();
    if !company.git(["status", "--porcelain"]).trim().is_empty() {
        company.commit("fixture: include generated publication files");
    }
    let origin = env.bare_remote("company-acme-origin");
    company.git(["remote", "add", "origin", origin.to_str().unwrap()]);
    company.git(["push", "--quiet", "-u", "origin", "main"]);
    github.set_branch(repo, "main", &company.head()).unwrap();

    (env, github, rt, company, project_yaml)
}

// spec: project/instrukt/spec/feature/runner/pull-request-review UC-RV4
#[test]
fn a_trusted_human_approved_knowledge_pull_request_reaches_the_standing_integrator() {
    const COMPANY_REPO: &str = "acme/company";

    let (mut env, github, rt, company, _) =
        setup_company_review_env(COMPANY_REPO, "proposal-docs", false);
    let initial_main = company.head();
    assert!(
        !env.instrukt_home()
            .join("companies/acme/.instrukt/proposals")
            .exists(),
        "no local proposal records exist before GitHub PRs arrive"
    );

    let push_branch = |branch: &str, files: &[(&str, &str)]| -> String {
        company.git(["checkout", "--quiet", "-b", branch, "main"]);
        for (path, contents) in files {
            company.write(path, contents);
        }
        let sha = company.commit(&format!("docs: {branch}"));
        company.git(["push", "--quiet", "origin", branch]);
        company.git(["checkout", "--quiet", "main"]);
        github.set_branch(COMPANY_REPO, branch, &sha).unwrap();
        sha
    };

    let knowledge_doc = "---\ndescription: Pricing rules.\n---\n\n# Pricing — Concept\n\n## What\n\nFrames cost 450.\n\n## Why\n\nShared pricing.\n";
    let updated_index = "compression: off\nexpanded: [project/company-acme/concept/company, project/company-acme/concept/pricing]\n";

    // PR 1: Trusted human (OWNER) ready PR changing only company knowledge + rendered AGENTS.md.
    let human_knowledge_head = push_branch(
        "founder-knowledge",
        &[
            ("docs/project/concept/pricing.md", knowledge_doc),
            ("docs/project/index.yaml", updated_index),
            ("AGENTS.md", "# Company instructions\n"),
        ],
    );
    github
        .seed_pull(
            COMPANY_REPO,
            PullSeed {
                title: "Update company pricing".into(),
                head: "founder-knowledge".into(),
                base: "main".into(),
                draft: false,
                login: Some("founder".into()),
                association: Some("OWNER".into()),
                fork: None,
            },
        )
        .unwrap();

    // PR 2: Trusted human (MEMBER) ready PR touching a file outside company knowledge.
    let human_outside_head = push_branch(
        "member-workflow",
        &[
            ("docs/project/concept/pricing.md", knowledge_doc),
            (".github/workflows/ci.yml", "name: CI\n"),
        ],
    );
    github
        .seed_pull(
            COMPANY_REPO,
            PullSeed {
                title: "Update pricing and CI".into(),
                head: "member-workflow".into(),
                base: "main".into(),
                draft: false,
                login: Some("member".into()),
                association: Some("MEMBER".into()),
                fork: None,
            },
        )
        .unwrap();

    // PR 3: Configured App bot ready PR changing only company knowledge, without local proposal record.
    let bot_unrecorded_head = push_branch(
        "bot-knowledge",
        &[("docs/project/concept/pricing.md", knowledge_doc)],
    );
    github
        .seed_pull(
            COMPANY_REPO,
            PullSeed {
                title: "Bot knowledge PR without local proposal".into(),
                head: "bot-knowledge".into(),
                base: "main".into(),
                draft: false,
                login: Some("instruktai-author[bot]".into()),
                association: Some("NONE".into()),
                fork: None,
            },
        )
        .unwrap();

    // PR 4: Trusted human (COLLABORATOR) draft PR changing only company knowledge.
    let human_draft_head = push_branch(
        "collab-draft",
        &[("docs/project/concept/pricing.md", knowledge_doc)],
    );
    github
        .seed_pull(
            COMPANY_REPO,
            PullSeed {
                title: "Draft pricing note".into(),
                head: "collab-draft".into(),
                base: "main".into(),
                draft: true,
                login: Some("collaborator".into()),
                association: Some("COLLABORATOR".into()),
                fork: None,
            },
        )
        .unwrap();

    let delivered_heads = |log: &str, event: &str| -> Vec<String> {
        log.lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|envelope| envelope["type"] == event)
            .filter_map(|envelope| envelope["data"]["head"].as_str().map(str::to_owned))
            .collect()
    };
    let threads_of = |procedure: &str| -> Vec<String> {
        rt.fake()
            .threads()
            .into_iter()
            .filter(|thread| crate::common::standing_procedure(&rt.fake().key(thread), procedure))
            .collect()
    };
    let handed_over = || -> Vec<String> {
        threads_of("sdlc/procedure/lifecycle/integrate")
            .iter()
            .flat_map(|thread| delivered_heads(&rt.input_log(thread), "runner.proposal_approved"))
            .collect()
    };

    let base_time: jiff::Timestamp = "2026-06-01T12:00:00Z".parse().unwrap();
    let tick_at = |env: &mut TestEnv, minutes: i64| {
        env.set_env(
            "INSTRUKT_NOW",
            &(base_time + jiff::SignedDuration::from_mins(minutes)).to_string(),
        );
        env.run(env.home(), ["tick"]).success();
        env.remove_env("INSTRUKT_NOW");
    };

    // Tick 1: commit-reviewer wakes for PRs 1, 2, and 3 (not draft PR 4); integrator is idle.
    tick_at(&mut env, 1);
    let reviewers = threads_of("sdlc/procedure/lifecycle/work/review-commits");
    assert_eq!(
        reviewers.len(),
        3,
        "ready PRs 1, 2, and 3 wake commit-reviewer; draft PR 4 does not"
    );
    let reviewer_of = |head: &str| -> String {
        reviewers
            .iter()
            .find(|thread| delivered_heads(&rt.input_log(thread), "runner.review_needed") == [head])
            .unwrap_or_else(|| panic!("expected reviewer thread for head {head}"))
            .clone()
    };
    let r1 = reviewer_of(&human_knowledge_head);
    let r2 = reviewer_of(&human_outside_head);
    let r3 = reviewer_of(&bot_unrecorded_head);
    assert!(
        reviewers.iter().all(|thread| !delivered_heads(
            &rt.input_log(thread),
            "runner.review_needed"
        )
        .contains(&human_draft_head)),
        "draft PR must not wake commit-reviewer"
    );
    assert!(
        handed_over().is_empty(),
        "integrator must not be woken before approving verdicts are recorded"
    );

    // Record approving verdicts covering origin/main for PRs 1, 2, and 3.
    let record_approve = |thread: &str, head: &str| {
        let base = company.git(["merge-base", head, "origin/main"]);
        env.instrukt(company.path())
            .env("T3CODE_THREAD_ID", rt.native_id(thread))
            .args([
                "review",
                "record",
                "--head",
                head,
                "--base",
                base.trim(),
                "--verdict",
                "approve",
                "--report",
                "-",
            ])
            .write_stdin("# Review\n\nVerdict: approve\n")
            .assert()
            .success();
        rt.set_status(thread, "ended ok");
    };
    record_approve(&r1, &human_knowledge_head);
    record_approve(&r2, &human_outside_head);
    record_approve(&r3, &bot_unrecorded_head);

    // Tick 2: only PR 1 (trusted human, knowledge-only, approved) wakes the standing integrator.
    tick_at(&mut env, 2);
    assert_eq!(
        handed_over(),
        vec![human_knowledge_head.as_str()],
        "only the trusted human's approved knowledge-only PR must wake the standing integrator"
    );
    assert_eq!(
        company.git(["rev-parse", "origin/main"]).trim(),
        initial_main.as_str(),
        "instrukt itself must never move origin/main"
    );
}

fn github_publications_snapshot(
    github: &FakeGitHub,
    repo: &str,
    pr: u64,
    head: &str,
) -> serde_json::Value {
    let normalize_head = |value: &serde_json::Value| -> serde_json::Value {
        if value.as_str() == Some(head) {
            serde_json::json!("<head>")
        } else {
            value.clone()
        }
    };
    let statuses: Vec<serde_json::Value> = github
        .statuses(repo, head)
        .unwrap()
        .into_iter()
        .map(|s| {
            serde_json::json!({
                "context": s["context"],
                "state": s["state"],
            })
        })
        .collect();
    let reviews: Vec<serde_json::Value> = github
        .reviews(repo, pr)
        .unwrap()
        .into_iter()
        .map(|r| {
            serde_json::json!({
                "state": r["state"],
                "commit_id": normalize_head(&r["commit_id"]),
            })
        })
        .collect();
    serde_json::json!({
        "statuses": statuses,
        "reviews": reviews,
    })
}

// spec: project/instrukt/spec/feature/runner/pull-request-review UC-RV5
#[test]
fn an_exempted_ready_pull_request_receives_derived_review_status_and_review_without_starting_a_reviewer()
 {
    let project = Reviewed::opted_in();
    let exempted_head = project.push("exempted-pr", "fmt.txt");
    project
        .env
        .instrukt(project.root())
        .args([
            "review",
            "exempt",
            "--commit",
            &exempted_head,
            "--basis",
            "formatting only",
        ])
        .assert()
        .success();
    let pr = project.open("exempted-pr", false);
    project.tick();

    assert_eq!(project.rt.started_count(), 0);
    insta::assert_json_snapshot!(
        github_publications_snapshot(&project.github, REPOSITORY, pr, &exempted_head),
        @r#"
    {
      "statuses": [
        {
          "context": "instrukt/review",
          "state": "success"
        },
        {
          "context": "instrukt/review",
          "state": "success"
        }
      ],
      "reviews": [
        {
          "state": "APPROVED",
          "commit_id": "<head>"
        }
      ]
    }
    "#
    );
}

struct CompanyConfigPrFixture {
    env: TestEnv,
    github: FakeGitHub,
    rt: FakeRuntime,
    company: crate::common::Repo,
    project_yaml: String,
    company_yaml: String,
}

impl CompanyConfigPrFixture {
    const REPO: &str = "acme/company-config";

    fn new() -> Self {
        let (env, github, rt, company, project_yaml) =
            setup_company_review_env(Self::REPO, "proposal-config-docs", true);
        let company_yaml = format!(
            "schema_version: {}\ncompany: company-acme\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        );
        Self {
            env,
            github,
            rt,
            company,
            project_yaml,
            company_yaml,
        }
    }

    fn push_exempted(&self, branch: &str, files: &[(&str, &str)]) -> String {
        self.company
            .git(["checkout", "--quiet", "-b", branch, "main"]);
        for (path, contents) in files {
            self.company.write(path, contents);
        }
        let sha = self.company.commit(&format!("config: {branch}"));
        self.company.git(["push", "--quiet", "origin", branch]);
        self.company.git(["checkout", "--quiet", "main"]);
        self.github.set_branch(Self::REPO, branch, &sha).unwrap();
        self.env
            .instrukt(self.company.path())
            .args([
                "review",
                "exempt",
                "--commit",
                &sha,
                "--basis",
                "schema-validated config update",
            ])
            .assert()
            .success();
        sha
    }

    fn tick(&mut self) {
        self.env.set_env("INSTRUKT_NOW", "2026-06-02T12:00:00Z");
        self.env.run(self.env.home(), ["tick"]).success();
        self.env.remove_env("INSTRUKT_NOW");
    }

    fn logged_events(&self, head: &str) -> Vec<serde_json::Value> {
        let home = instrukt_core::home::Home::at_user_home(self.env.home().to_path_buf());
        let Some(db) = instrukt_core::state_db::StateRead::open(&home).unwrap() else {
            return Vec::new();
        };
        let mut stmt = db
            .conn()
            .prepare(
                "SELECT name, json_extract(payload, '$.head'), json_extract(payload, '$.pull_request')
                 FROM events
                 ORDER BY seq ASC",
            )
            .unwrap();
        stmt.query_map([], |row| {
            let name: String = row.get(0)?;
            let event_head: Option<String> = row.get(1)?;
            let pull_request: Option<u64> = row.get(2)?;
            let normalized_head = match event_head.as_deref() {
                Some(sha) if sha == head => Some("<head>".to_owned()),
                _ => event_head,
            };
            Ok(serde_json::json!({
                "name": name,
                "head": normalized_head,
                "pull_request": pull_request,
            }))
        })
        .unwrap()
        .map(|row| row.unwrap())
        .collect()
    }
}

#[test]
fn trusted_human_exempted_company_config_pr_emits_proposal_approved_without_review() {
    let mut fx = CompanyConfigPrFixture::new();
    let head = fx.push_exempted(
        "human-config",
        &[
            ("company.yaml", &format!("{}members: []\n", fx.company_yaml)),
            (
                "instrukt.yaml",
                &format!(
                    "{}review: {{automatic: true, owner_approval: false}}\n",
                    fx.project_yaml
                ),
            ),
        ],
    );
    let pr = fx
        .github
        .seed_pull(
            CompanyConfigPrFixture::REPO,
            PullSeed {
                title: "Update company config".into(),
                head: "human-config".into(),
                base: "main".into(),
                draft: false,
                login: Some("founder".into()),
                association: Some("OWNER".into()),
                fork: None,
            },
        )
        .unwrap();

    fx.tick();

    assert_eq!(fx.rt.started_count(), 1);
    insta::assert_json_snapshot!(
        serde_json::json!({
            "events": fx.logged_events(&head),
            "github": github_publications_snapshot(&fx.github, CompanyConfigPrFixture::REPO, pr, &head),
        }),
        @r#"
    {
      "events": [
        {
          "name": "instrukt.upkeep.publication.stalled",
          "head": null,
          "pull_request": null
        },
        {
          "name": "runner.proposal_approved",
          "head": "<head>",
          "pull_request": 1
        }
      ],
      "github": {
        "statuses": [
          {
            "context": "instrukt/review",
            "state": "success"
          },
          {
            "context": "instrukt/review",
            "state": "success"
          }
        ],
        "reviews": [
          {
            "state": "APPROVED",
            "commit_id": "<head>"
          }
        ]
      }
    }
    "#
    );
}

#[test]
fn bot_exempted_company_config_pr_does_not_emit_proposal_approved() {
    let mut fx = CompanyConfigPrFixture::new();
    let head = fx.push_exempted(
        "bot-config",
        &[("company.yaml", &format!("{}members: []\n", fx.company_yaml))],
    );
    let pr = fx
        .github
        .seed_pull(
            CompanyConfigPrFixture::REPO,
            PullSeed {
                title: "Bot config update".into(),
                head: "bot-config".into(),
                base: "main".into(),
                draft: false,
                login: Some("instruktai-author[bot]".into()),
                association: Some("NONE".into()),
                fork: None,
            },
        )
        .unwrap();

    fx.tick();

    assert_eq!(fx.rt.started_count(), 0);
    insta::assert_json_snapshot!(
        serde_json::json!({
            "events": fx.logged_events(&head),
            "github": github_publications_snapshot(&fx.github, CompanyConfigPrFixture::REPO, pr, &head),
        }),
        @r#"
    {
      "events": [
        {
          "name": "instrukt.upkeep.publication.stalled",
          "head": null,
          "pull_request": null
        }
      ],
      "github": {
        "statuses": [
          {
            "context": "instrukt/review",
            "state": "success"
          },
          {
            "context": "instrukt/review",
            "state": "success"
          }
        ],
        "reviews": [
          {
            "state": "APPROVED",
            "commit_id": "<head>"
          }
        ]
      }
    }
    "#
    );
}

fn outside_calls_for_caller(project: &Reviewed, at: jiff::Timestamp, caller: &str) -> (u64, u64) {
    let out = project
        .env
        .instrukt(project.root())
        .env("INSTRUKT_NOW", at.to_string())
        .args(["status", "--json"])
        .assert()
        .success();
    let report: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let mut charged = 0u64;
    let mut uncharged = 0u64;
    for service in report["outside_calls"]["services"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["service"].as_str() == Some("github"))
    {
        for entry in service["top_callers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["caller"].as_str() == Some(caller))
        {
            charged += entry["charged"].as_u64().unwrap_or(0);
            uncharged += entry["uncharged"].as_u64().unwrap_or(0);
        }
    }
    (charged, uncharged)
}

#[test]
fn a_change_github_announces_is_acted_on_before_the_sweep_and_reads_only_what_it_names() {
    use crate::fixtures::webhooks as hooks;

    let mut project = Reviewed::opted_in();
    project
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "write")
        .unwrap();
    let home = instrukt_core::home::Home::at_user_home(project.env.home().to_path_buf());
    instrukt_core::config::set_secret(&home, "GH_HOOK", hooks::SECRET).unwrap();
    let layer = project.repo.read("instrukt.yaml");
    project.repo.write(
        "instrukt.yaml",
        &format!("{layer}webhooks:\n  github:\n    verify: github\n    secret: '${{GH_HOOK}}'\n"),
    );
    project.repo.commit("config: add github webhook");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    project
        .github
        .set_branch(REPOSITORY, "main", &project.repo.head())
        .unwrap();
    sync(&project.env, &project.repo);

    // The first pull request is reviewed when the sweep finds it.
    let head = project.push("feature-a", "a.txt");
    let known = project.open("feature-a", false);
    project.rt.open_session_in("reviewer", project.repo.path());
    project.record("reviewer", &head, "approve").success();
    let t0: jiff::Timestamp = "2030-03-01T12:00:00Z".parse().unwrap();
    project.tick_at(t0);
    assert_eq!(project.github.reviews(REPOSITORY, known).unwrap().len(), 1);

    let machine = instrukt_core::machine::machine_id(&home)
        .unwrap()
        .as_str()
        .to_owned();
    let receiver = hooks::Receiver::start_for_env(&project.env, &machine, false);
    let announce = |event: &str, payload: serde_json::Value| {
        let bytes = serde_json::to_vec(&payload).unwrap();
        let signature = hooks::signature(&bytes, hooks::SECRET);
        let (status, body) = receiver.request(
            "POST",
            "/hooks/inbound/project/demo/github",
            &bytes,
            &[
                ("X-Hub-Signature-256", &signature),
                ("X-GitHub-Event", event),
            ],
        );
        assert_eq!(status, 202, "webhook rejected ({status}): {body}");
    };
    // One wake between sweeps: what it asked GitHub, and how many calls it
    // reports as charged for observing pull requests.
    let observe = |project: &mut Reviewed, minutes: i64| {
        let now = t0 + jiff::SignedDuration::from_mins(minutes);
        let before = project.github.requests().unwrap().len();
        let (charged, _) = outside_calls_for_caller(project, now, "runner.review.observe");
        project.tick_at(now);
        let (after, _) = outside_calls_for_caller(project, now, "runner.review.observe");
        let requests = project.github.requests().unwrap().split_off(before);
        (requests, after - charged)
    };
    let reads = |requests: &[instrukt_test_support::github::RecordedRequest], pull: u64| {
        requests
            .iter()
            .filter(|request| {
                request.app_login == Some("instruktai[bot]")
                    && request.method == "GET"
                    && [
                        format!("/repos/{REPOSITORY}/pulls/{pull}/reviews"),
                        format!("/repos/{REPOSITORY}/pulls/{pull}/comments"),
                        format!("/repos/{REPOSITORY}/issues/{pull}/comments"),
                    ]
                    .contains(&request.path)
            })
            .count()
    };

    // A second pull request is opened, and GitHub says so.
    let opened_head = project.push("feature-b", "b.txt");
    let opened = project.open("feature-b", false);
    announce(
        "pull_request",
        serde_json::json!({
            "action": "opened",
            "number": opened,
            "repository": {"full_name": REPOSITORY},
            "pull_request": {"number": opened, "head": {"sha": opened_head}}
        }),
    );
    let started = project.rt.started_count();
    let (requests, charged) = observe(&mut project, 2);
    assert_eq!(
        project.rt.started_count(),
        started + 1,
        "its review starts without waiting for the sweep"
    );
    let listed = requests
        .iter()
        .filter(|request| {
            request.method == "GET" && request.path == format!("/repos/{REPOSITORY}/pulls")
        })
        .count();
    assert_eq!(
        (listed, charged),
        (1, 1),
        "the open pull requests are listed once, and that is what it costs"
    );

    // A collaborator comments on the first one, and GitHub says so.
    project
        .github
        .seed_pull_comment(
            REPOSITORY,
            known,
            "alice",
            "COLLABORATOR",
            "Can we simplify this branch?",
            None,
        )
        .unwrap();
    announce(
        "pull_request_review_comment",
        serde_json::json!({
            "action": "created",
            "repository": {"full_name": REPOSITORY},
            "pull_request": {"number": known},
            "comment": {"id": 9001}
        }),
    );
    let (requests, charged) = observe(&mut project, 4);
    assert_eq!(
        logged_heads(&project, "runner.review_input_received"),
        [head].into_iter().collect(),
        "the comment reaches the reviewer of its pull request"
    );
    assert_eq!(
        (reads(&requests, known), reads(&requests, opened)),
        (3, 0),
        "only the named pull request's three co-review surfaces are read: {requests:?}"
    );
    let answered_anew = requests
        .iter()
        .filter(|request| request.app_login == Some("instruktai[bot]") && request.status != 304)
        .filter(|request| {
            request
                .repository_path(REPOSITORY)
                .is_some_and(|path| match path.as_slice() {
                    ["pulls" | "issues", number, ..] => number.parse::<u64>() == Ok(known),
                    ["collaborators", _, "permission"] => true,
                    _ => false,
                })
                || (request.path == "/graphql"
                    && request.json()["variables"]
                        .as_object()
                        .is_some_and(|variables| !variables.is_empty()))
        })
        .count();
    assert_eq!(
        charged,
        u64::try_from(answered_anew).unwrap(),
        "`instrukt status` reports the calls GitHub charged: {requests:?}"
    );
}

#[test]
fn sweep_reads_open_listing_and_eligible_coreview_conditionally_with_zero_charged_304() {
    let mut project = Reviewed::opted_in();
    project.push("feature", "one.txt");
    project.open("feature", false);

    let t0: jiff::Timestamp = "2030-03-02T12:00:00Z".parse().unwrap();
    project.tick_at(t0);
    assert_eq!(project.rt.started_count(), 1);

    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    let (obs_charged_before, obs_uncharged_before) =
        outside_calls_for_caller(&project, t1, "runner.review.observe");
    let reqs_before = project.github.requests().unwrap().len();

    // Advance past the 30m sweep interval with nothing changed on GitHub:
    // conditional ETag reads for both open-PR listing and eligible co-review
    // return 304 Not Modified -> 0 charged calls.
    project.tick_at(t1);

    let (obs_charged_after, obs_uncharged_after) =
        outside_calls_for_caller(&project, t1, "runner.review.observe");
    let new_reqs = &project.github.requests().unwrap()[reqs_before..];
    let listing_hit = new_reqs
        .iter()
        .any(|r| r.method == "GET" && r.path == format!("/repos/{REPOSITORY}/pulls"));
    let coreview_hit = new_reqs
        .iter()
        .any(|r| r.method == "GET" && r.path == format!("/repos/{REPOSITORY}/pulls/1/reviews"));

    assert!(
        listing_hit,
        "sweep must conditionally re-check open PR listing"
    );
    assert!(
        coreview_hit,
        "sweep must conditionally re-check eligible co-review"
    );
    assert_eq!(
        obs_charged_after - obs_charged_before,
        0,
        "unchanged listing + co-review sweep must incur 0 charged calls"
    );
    assert!(
        obs_uncharged_after >= obs_uncharged_before + 4,
        "unchanged listing + co-review sweep must record 304 uncharged calls (1 listing + 3 co-review surfaces)"
    );
}

#[test]
fn local_verdict_acts_between_sweeps_from_cached_pages_without_relisting_pulls() {
    let mut project = Reviewed::opted_in();
    let head = project.push("feature", "one.txt");
    let pr = project.open("feature", false);

    let t0: jiff::Timestamp = "2030-03-03T12:00:00Z".parse().unwrap();
    project.tick_at(t0);
    assert_eq!(project.rt.started_count(), 1);

    // Record the approving verdict locally, then run a tick between sweeps (+2m).
    let reviewer = project.rt.native_id("s1");
    project.record(&reviewer, &head, "approve").success();

    let reqs_before = project.github.requests().unwrap().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));

    let list_reads = project.github.requests().unwrap()[reqs_before..]
        .iter()
        .filter(|req| req.method == "GET" && req.path == format!("/repos/{REPOSITORY}/pulls"))
        .count();
    assert_eq!(
        list_reads, 0,
        "local verdict publication must use cached open-PR pages without re-listing pulls"
    );
    assert_eq!(
        project.github.reviews(REPOSITORY, pr).unwrap().len(),
        1,
        "PR review must be published on the very next tick from cached pull pages"
    );
    let statuses = project.github.statuses(REPOSITORY, &head).unwrap();
    assert!(
        statuses
            .iter()
            .any(|s| s["context"] == "instrukt/review" && s["state"] == "success"),
        "commit review status must be published from cached pull pages: {statuses:?}"
    );
}

const COMPANY_REPO: &str = "acme/company";
const PROJECT_APP: u64 = 1;

fn setup_company_proposal(allow_proposal_open: bool) -> (TestEnv, FakeGitHub, String) {
    let (env, github, _rt, company, _) =
        setup_company_review_env(COMPANY_REPO, "proposal-docs", false);
    if !allow_proposal_open {
        github
            .set_installation_permissions(
                PROJECT_APP,
                serde_json::json!({
                    "contents": "read",
                    "pull_requests": "read",
                    "issues": "write",
                    "checks": "read",
                    "statuses": "read",
                    "metadata": "read"
                }),
            )
            .unwrap();
    }

    // Push a proposal branch and record its atomic local proposal entry.
    let knowledge_doc = "---\ndescription: Pricing rules.\n---\n\n# Pricing — Concept\n\n## What\n\nFrames cost 450.\n\n## Why\n\nShared pricing.\n";
    let updated_index = "compression: off\nexpanded: [project/company-acme/concept/company, project/company-acme/concept/pricing]\n";
    company.git(["checkout", "--quiet", "-b", "knowledge/pricing", "main"]);
    company.write("docs/project/concept/pricing.md", knowledge_doc);
    company.write("docs/project/index.yaml", updated_index);
    let proposal_sha = company.commit("docs: add pricing");
    company.git(["push", "--quiet", "origin", "knowledge/pricing"]);
    company.git(["checkout", "--quiet", "main"]);
    github
        .set_branch(COMPANY_REPO, "knowledge/pricing", &proposal_sha)
        .unwrap();

    let proposals_dir = env
        .instrukt_home()
        .join("companies/acme/.instrukt/proposals");
    std::fs::create_dir_all(&proposals_dir).unwrap();
    let entry = serde_json::json!({
        "company": "acme",
        "commit_sha": proposal_sha,
        "branch": "knowledge/pricing",
        "session": "t3:company-agent-1",
        "recorded_at": "2030-03-04T11:59:00Z",
        "asked": {
            "kind": "administrator",
            "identity": "U1",
            "name": "Founder",
            "is_direct": true
        }
    });
    std::fs::write(
        proposals_dir.join(format!("{proposal_sha}.json")),
        serde_json::to_string_pretty(&entry).unwrap(),
    )
    .unwrap();

    (env, github, proposal_sha)
}

#[test]
fn admitted_company_proposal_opened_once_and_recorded_in_read_heads() {
    let (mut env, github, proposal_sha) = setup_company_proposal(true);

    // Tick 1 (start sweep): opens the proposal PR and records (proposal, knowledge/pricing, sha) in read_heads.
    let t0: jiff::Timestamp = "2030-03-04T12:00:00Z".parse().unwrap();
    env.set_env("INSTRUKT_NOW", &t0.to_string());
    env.run(env.home(), ["tick"]).success();
    env.remove_env("INSTRUKT_NOW");
    assert_eq!(
        github.pulls(COMPANY_REPO).unwrap().len(),
        1,
        "tick 1 must open the admitted proposal PR"
    );

    let db = instrukt_core::state_db::rusqlite::Connection::open(
        env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let recorded_head: Option<String> = db
        .query_row(
            "SELECT head FROM read_heads WHERE project = 'company-acme' AND subject_kind = 'proposal' AND subject_key = 'knowledge/pricing'",
            [],
            |row| row.get(0),
        )
        .ok();
    assert_eq!(
        recorded_head.as_deref(),
        Some(proposal_sha.as_str()),
        "proposal head must be persisted in read_heads"
    );

    // Tick 2 (between sweeps, +2m): proposal head is already in read_heads, so
    // neither heads_pull nor open_proposal nor proposal_readiness runs again.
    let reqs_before = github.requests().unwrap().len();
    env.set_env(
        "INSTRUKT_NOW",
        &(t0 + jiff::SignedDuration::from_mins(2)).to_string(),
    );
    env.run(env.home(), ["tick"]).success();
    env.remove_env("INSTRUKT_NOW");

    let new_reqs = &github.requests().unwrap()[reqs_before..];
    assert!(
        new_reqs.is_empty(),
        "recorded proposal head must make 0 GitHub calls on idle tick (no heads_pull, open_proposal, or proposal_readiness): {new_reqs:?}"
    );
}

#[test]
fn unmet_proposal_readiness_records_head_and_stays_quiet_on_idle_rounds() {
    let (mut env, github, _proposal_sha) = setup_company_proposal(false);

    // Tick 1 (start sweep): readiness is Unmet -> no PR opened, head recorded in read_heads.
    let t0: jiff::Timestamp = "2030-03-04T12:00:00Z".parse().unwrap();
    env.set_env("INSTRUKT_NOW", &t0.to_string());
    env.run(env.home(), ["tick"]).success();
    env.remove_env("INSTRUKT_NOW");
    assert!(
        github.pulls(COMPANY_REPO).unwrap().is_empty(),
        "unmet proposal readiness must not open a PR"
    );

    // Tick 2 (between sweeps, +2m): idle round must spend 0 GitHub calls instead
    // of re-asking proposal_readiness on every wake (`RV-3`).
    let reqs_before = github.requests().unwrap().len();
    env.set_env(
        "INSTRUKT_NOW",
        &(t0 + jiff::SignedDuration::from_mins(2)).to_string(),
    );
    env.run(env.home(), ["tick"]).success();
    env.remove_env("INSTRUKT_NOW");
    let idle_reqs = &github.requests().unwrap()[reqs_before..];
    assert!(
        idle_reqs.is_empty(),
        "unmet proposal readiness must stay quiet on idle rounds between sweeps: {idle_reqs:?}"
    );
}

#[test]
fn a_started_review_and_its_replacement_run_on_another_provider_than_the_commits_author() {
    let mut project = Reviewed::opted_in();
    std::fs::write(
        project.env.instrukt_home().join("agents.yaml"),
        "schema_version: 5\nroles: {commit-reviewer: {candidates: [{profile: kiro, model: claude-opus-5.5}, {profile: codex, model: gpt-6-astra, effort: high}]}}\n",
    )
    .unwrap();
    // The one thread the runner has open, and the model it was started on.
    let reviewer = |project: &Reviewed| {
        let runtime = project.rt.fake();
        let mut threads = runtime.threads();
        threads.retain(|id| id != "author");
        assert_eq!(threads.len(), 1);
        (threads[0].clone(), runtime.model(&threads[0]))
    };
    project.rt.open_session("author");
    project
        .rt
        .fake()
        .change("author", "model", "claude-opus-5-5".into());
    project.push_as("feature", "one.txt", "Session: t3:author");
    project.open("feature", false);
    project.tick();
    let (first, started) = reviewer(&project);

    // The reviewing session is gone: its successor takes over the review.
    project.rt.fake().delete(&first);
    project.push("feature", "two.txt");
    project.tick_at(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(5));
    let (second, replaced) = reviewer(&project);
    assert_ne!(first, second);
    assert_eq!([started, replaced], ["gpt-6-astra", "gpt-6-astra"]);
}

/// One correction followed across every owner it passes: an approval is no
/// merge, a merge is no publication, and what a delivery states is confirmed
/// only by the read that returns it.
#[test]
fn an_outside_correction_reaches_the_company_skill_and_the_next_scheduled_work()
-> anyhow::Result<()> {
    use crate::fixtures::corrected::{
        Corrected, PRICING, PRICING_FILE, PROCEDURE, pricing, returned, section, stated,
    };
    use instrukt_core::{home::Home, ids::ProjectSlug, publication::PublishedRecord};
    const COMPANY_REPO: &str = "acme/company";
    const SKILL: &str = "skills/acme/SKILL.md";
    const CATALOG: &str = ".claude-plugin/marketplace.json";

    let env = TestEnv::new();
    let github = crate::common::github::start();
    github.add_repo(COMPANY_REPO).unwrap();
    env.configure_github(&github);
    let mut c = Corrected::new(
        env,
        &format!("review: {{automatic: true}}\ngithub: {{repository: {COMPANY_REPO}}}\n"),
    );
    c.env.configure_github(&github);
    c.env.set_env("GITHUB_TOKEN", "test-token");
    github
        .set_installation_permissions(
            REVIEWER_APP,
            serde_json::json!({
                "contents": "read",
                "pull_requests": "write",
                "statuses": "write",
                "issues": "write",
                "checks": "read"
            }),
        )
        .unwrap();
    sync(&c.env, &proposal_procedures(&c.env, "proposal-docs"));
    c.env.run(c.acme.path(), ["docs", "skills"]).success();
    c.acme.commit("docs: generate the company skill");
    let origin = c.env.bare_remote("company-acme-origin");
    c.acme
        .git(["remote", "add", "origin", origin.to_str().unwrap()]);
    c.acme.git(["push", "--quiet", "-u", "origin", "main"]);
    let main = c.acme.head();
    github.set_branch(COMPANY_REPO, "main", &main).unwrap();
    sync(&c.env, &c.acme);
    // Git's own hook publishes what a tick brings into the checkout.
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_instrukt"),
        c.env.path("runtime-bin/instrukt"),
    )
    .unwrap();
    c.env.run(c.acme.path(), ["hooks", "install"]).success();
    assert!(c.acme.git(["status", "--porcelain"]).is_empty());

    // Someone outside instrukt proposes a correction, then corrects it.
    let contributor = c.env.clone_repo(&origin, "contributor");
    contributor.git(["checkout", "--quiet", "-b", "prices"]);
    let propose = |text: &str| {
        contributor.write(PRICING_FILE, &pricing(&format!("{text}\n")));
        let head = contributor.commit("docs: correct the price of a frame");
        contributor.git(["push", "--quiet", "origin", "prices"]);
        github.set_branch(COMPANY_REPO, "prices", &head).unwrap();
        head
    };
    let superseded = propose("Frames cost 430.");
    let reviewed = propose("Frames cost 440.");
    github
        .seed_pull(
            COMPANY_REPO,
            PullSeed {
                title: "Correct the price of a frame".into(),
                head: "prices".into(),
                base: "main".into(),
                draft: false,
                login: Some("founder".into()),
                association: Some("OWNER".into()),
                fork: None,
            },
        )
        .unwrap();
    let heads_of = |c: &Corrected, procedure: &str, event: &str| -> Vec<(String, String)> {
        let fake = c.rt.fake();
        fake.threads()
            .into_iter()
            .filter(|thread| crate::common::standing_procedure(&fake.key(thread), procedure))
            .flat_map(|thread| {
                c.rt.input_log(&thread)
                    .lines()
                    .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                    .filter(|envelope| envelope["type"] == event)
                    .filter_map(|envelope| envelope["data"]["head"].as_str().map(str::to_owned))
                    .map(|head| (thread.clone(), head))
                    .collect::<Vec<_>>()
            })
            .collect()
    };

    // The review is asked for the current head and its verdict binds to it.
    let first = stated(&c.work_of(5)?)?;
    let asked = heads_of(
        &c,
        "sdlc/procedure/lifecycle/work/review-commits",
        "runner.review_needed",
    );
    let [(reviewer, head)] = asked.as_slice() else {
        panic!("one review of the current head: {asked:?}");
    };
    assert_eq!(head, &reviewed);
    assert_ne!(head, &superseded);
    c.acme.git(["fetch", "--quiet", "origin"]);
    c.env
        .instrukt(c.acme.path())
        .env("T3CODE_THREAD_ID", c.rt.native_id(reviewer))
        .args(["review", "record", "--head", &reviewed, "--base", &main])
        .args(["--verdict", "approve", "--report", "-"])
        .write_stdin("# Review\n\nVerdict: approve\n")
        .assert()
        .success();
    c.rt.set_status(reviewer, "ended ok");

    // The approval hands the head to integration; nothing is merged, and
    // the running responsibility still works under the old price.
    assert_eq!(stated(&c.work_of(6)?)?, first);
    insta::assert_snapshot!(section(&c.read(&[PRICING])?, "What"), @"Frames cost 400.");
    let handed_over: Vec<_> = heads_of(
        &c,
        "sdlc/procedure/lifecycle/integrate",
        "runner.proposal_approved",
    )
    .into_iter()
    .map(|(_, head)| head)
    .collect();
    assert_eq!(handed_over, [reviewed.as_str()]);
    assert_eq!(
        c.acme
            .git(["ls-remote", "origin", "refs/heads/main"])
            .split_once('\t')
            .unwrap()
            .0,
        main
    );

    // Integration puts exactly that head on the canonical branch, in a
    // checkout of its own, and the skill is generated from it.
    let integration = c.env.clone_repo(&origin, "integration");
    let version = || -> Vec<u64> {
        let catalog: serde_json::Value = serde_json::from_str(&integration.read(CATALOG)).unwrap();
        catalog["plugins"][0]["version"]
            .as_str()
            .unwrap()
            .split('.')
            .map(|number| number.parse().unwrap())
            .collect()
    };
    let before = version();
    integration.git(["merge", "--quiet", "--ff-only", &reviewed]);
    integration.git(["push", "--quiet", "origin", "main"]);
    github.set_branch(COMPANY_REPO, "main", &reviewed).unwrap();
    c.env.run(integration.path(), ["docs", "skills"]).success();
    let changed_skill: Vec<_> = integration
        .git(["diff", "--unified=0", "HEAD", "--", SKILL])
        .lines()
        .skip_while(|line| !line.starts_with("@@"))
        .filter(|line| !line.starts_with("@@"))
        .map(str::to_owned)
        .collect();
    insta::assert_snapshot!(changed_skill.join("\n"), @"
    -Frames cost 400.
    +Frames cost 440.
    ");
    assert_eq!(version(), [before[0], before[1], before[2] + 1]);
    let generated = integration.commit("docs: generate the company skill");
    c.env.run(integration.path(), ["docs", "skills"]).success();
    assert!(integration.git(["status", "--porcelain"]).is_empty());
    integration.git(["push", "--quiet", "origin", "main"]);
    github.set_branch(COMPANY_REPO, "main", &generated).unwrap();

    // The company's computer publishes what was integrated.
    let home = Home::at_user_home(c.env.home().to_path_buf());
    let company = ProjectSlug::parse("company-acme").unwrap();
    c.env.set_env("INSTRUKT_NOW", "2030-01-06T09:00:00Z");
    c.env.run(c.env.home(), ["tick"]).success();
    c.env.remove_env("INSTRUKT_NOW");
    crate::common::wait_until(
        "publication of the integrated correction",
        std::time::Duration::from_secs(30),
        || {
            PublishedRecord::load(&home, &company)
                .unwrap()
                .is_some_and(|record| record.commit.as_str() == generated)
        },
    );

    // The next work of the same session states it; the reads confirm it.
    let session = c.session();
    let corrected = stated(&c.work_of(7)?)?;
    assert_eq!(c.session(), session);
    assert_eq!(corrected.procedure, first.procedure);
    assert_ne!(corrected.company, first.company);
    insta::assert_snapshot!(section(&c.read(&[PRICING])?, "What"), @"Frames cost 440.");
    assert_eq!(
        returned(&c.read(&[PROCEDURE, "--closure"])?)?,
        corrected.procedure
    );
    Ok(())
}
