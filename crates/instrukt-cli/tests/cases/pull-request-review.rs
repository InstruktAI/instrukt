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
    project.push("sketch", "draft.txt");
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
    project.tick_at(later + jiff::SignedDuration::from_secs(30));
    assert_eq!(
        (project.rt.started_count(), project.rt.sent_count("s1")),
        (1, 0),
        "observing the reviewed head again starts no second review"
    );

    project.push("feature", "two.txt");
    // Unnotified push is caught by the next safety sweep.
    let sweep_1 = later + jiff::SignedDuration::from_mins(31);
    project.tick_at(sweep_1);
    assert_eq!(
        project.rt.started_count() + project.rt.sent_count("s1"),
        2,
        "the new head is asked for in its own right"
    );

    project.github.set_pull_draft(REPOSITORY, sketch, false);
    let sweep_2 = sweep_1 + jiff::SignedDuration::from_mins(31);
    project.tick_at(sweep_2);
    assert_eq!(
        project.rt.started_count() + project.rt.sent_count("s1"),
        3,
        "the draft is reviewed once it is marked ready"
    );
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
        project.github.seed_pull(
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
        );
    };
    pull("from-fork", "dev", "MEMBER", Some("stranger/demo"));
    pull("outside", "passer-by", "CONTRIBUTOR", None);
    pull("deps", "renovate[bot]", "NONE", None);

    project.tick();

    assert_eq!(project.rt.started_count(), 0, "no review is started");
}

// spec: project/instrukt/spec/feature/runner/pull-request-review UC-RV4
#[test]
fn a_trusted_human_approved_knowledge_pull_request_reaches_the_standing_integrator() {
    const COMPANY_REPO: &str = "acme/company";

    let mut env = TestEnv::new();
    let github = FakeGitHub::start();
    github.add_repo(COMPANY_REPO);
    let rt = FakeRuntime::new(&env, "rt", false);
    global_layer_with(&env, "history: false", &[&rt], "ticks: off\n");
    github.configure(&env);
    env.set_env("GITHUB_TOKEN", "test-token");
    github.set_installation_permissions(
        REVIEWER_APP,
        serde_json::json!({
            "contents": "read",
            "pull_requests": "write",
            "statuses": "write",
            "issues": "write",
            "checks": "read"
        }),
    );

    // Publish review-commits and integrate procedures from a separate docs repo.
    let docs = docs_project(
        &env,
        "proposal-docs",
        &[
            (
                "instrukt.yaml",
                format!(
                    "schema_version: {}\nproject: proposal-docs\nmodules: {{todos: false}}\n",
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
    );
    sync(&env, &docs);

    // Initialize an isolated company repository with zero `.instrukt/proposals/` files.
    let company = env.git_repo("company-acme");
    company.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\nreview: {{automatic: true}}\ngithub: {{repository: {COMPANY_REPO}}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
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
    let initial_main = company.head();
    github.set_branch(COMPANY_REPO, "main", &initial_main);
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
        github.set_branch(COMPANY_REPO, branch, &sha);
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
    github.seed_pull(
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
    );

    // PR 2: Trusted human (MEMBER) ready PR touching a file outside company knowledge.
    let human_outside_head = push_branch(
        "member-workflow",
        &[
            ("docs/project/concept/pricing.md", knowledge_doc),
            (".github/workflows/ci.yml", "name: CI\n"),
        ],
    );
    github.seed_pull(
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
    );

    // PR 3: Configured App bot ready PR changing only company knowledge, without local proposal record.
    let bot_unrecorded_head = push_branch(
        "bot-knowledge",
        &[("docs/project/concept/pricing.md", knowledge_doc)],
    );
    github.seed_pull(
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
    );

    // PR 4: Trusted human (COLLABORATOR) draft PR changing only company knowledge.
    let human_draft_head = push_branch(
        "collab-draft",
        &[("docs/project/concept/pricing.md", knowledge_doc)],
    );
    github.seed_pull(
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
    );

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
            .filter(|thread| rt.fake().key(thread).contains(procedure))
            .collect()
    };
    let handed_over = || -> Vec<String> {
        threads_of("integrate")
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
    let reviewers = threads_of("review-commits");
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

// spec: project/instrukt/spec/feature/runner/pull-request-review UC-RV5
#[test]
fn exempted_pull_requests_derive_approval_and_trusted_human_company_config_reaches_integrator() {
    // Part 1: ordinary opted-in project receives derived approval + status with no reviewer started.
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

    assert_eq!(
        project.rt.started_count(),
        0,
        "an exempted PR head must start no commit-reviewer"
    );
    let statuses = project.github.statuses(REPOSITORY, &exempted_head);
    assert!(
        statuses
            .iter()
            .any(|s| s["context"] == "instrukt/review" && s["state"] == "success"),
        "expected success instrukt/review status for exempted PR head, got {statuses:?}"
    );
    let reviews = project.github.reviews(REPOSITORY, pr);
    assert!(
        reviews
            .iter()
            .any(|r| r["state"] == "APPROVED" && r["commit_id"] == exempted_head),
        "expected APPROVED PR review for exempted PR head, got {reviews:?}"
    );

    // Part 2: company repository hands off trusted-human exempted config PR on the same tick,
    // while refusing a bot PR touching company configuration.
    const COMPANY_REPO: &str = "acme/company-config";

    let mut env = TestEnv::new();
    let github = FakeGitHub::start();
    github.add_repo(COMPANY_REPO);
    let rt = FakeRuntime::new(&env, "rt", false);
    global_layer_with(&env, "history: false", &[&rt], "ticks: off\n");
    github.configure(&env);
    env.set_env("GITHUB_TOKEN", "test-token");
    github.set_installation_permissions(
        REVIEWER_APP,
        serde_json::json!({
            "contents": "read",
            "pull_requests": "write",
            "statuses": "write",
            "issues": "write",
            "checks": "read"
        }),
    );

    let docs = docs_project(
        &env,
        "proposal-config-docs",
        &[
            (
                "instrukt.yaml",
                format!(
                    "schema_version: {}\nproject: proposal-config-docs\nmodules: {{todos: false}}\n",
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
    );
    sync(&env, &docs);

    let company = env.git_repo("company-acme");
    let project_yaml = format!(
        "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\nreview: {{automatic: true}}\ngithub: {{repository: {COMPANY_REPO}}}\n",
        instrukt_core::config::PROJECT_SCHEMA_VERSION
    );
    let company_yaml = format!(
        "schema_version: {}\ncompany: company-acme\n",
        instrukt_core::config::COMPANY_SCHEMA_VERSION
    );
    company.write("instrukt.yaml", &project_yaml);
    company.write("company.yaml", &company_yaml);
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
    github.set_branch(COMPANY_REPO, "main", &company.head());

    let push_exempted = |branch: &str, files: &[(&str, &str)]| -> String {
        company.git(["checkout", "--quiet", "-b", branch, "main"]);
        for (path, contents) in files {
            company.write(path, contents);
        }
        let sha = company.commit(&format!("config: {branch}"));
        company.git(["push", "--quiet", "origin", branch]);
        company.git(["checkout", "--quiet", "main"]);
        github.set_branch(COMPANY_REPO, branch, &sha);
        env.instrukt(company.path())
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
    };

    let human_config_head = push_exempted(
        "human-config",
        &[
            ("company.yaml", &format!("{company_yaml}members: []\n")),
            (
                "instrukt.yaml",
                &format!("{project_yaml}review: {{automatic: true, owner_approval: false}}\n"),
            ),
        ],
    );
    let human_pr = github.seed_pull(
        COMPANY_REPO,
        PullSeed {
            title: "Update company config".into(),
            head: "human-config".into(),
            base: "main".into(),
            draft: false,
            login: Some("founder".into()),
            association: Some("OWNER".into()),
            fork: None,
        },
    );

    let bot_config_head = push_exempted(
        "bot-config",
        &[("company.yaml", &format!("{company_yaml}members: []\n"))],
    );
    let bot_pr = github.seed_pull(
        COMPANY_REPO,
        PullSeed {
            title: "Bot config update".into(),
            head: "bot-config".into(),
            base: "main".into(),
            draft: false,
            login: Some("instruktai-author[bot]".into()),
            association: Some("NONE".into()),
            fork: None,
        },
    );

    env.set_env("INSTRUKT_NOW", "2026-06-02T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    env.remove_env("INSTRUKT_NOW");

    let review_threads: Vec<String> = rt
        .fake()
        .threads()
        .into_iter()
        .filter(|thread| rt.fake().key(thread).contains("review-commits"))
        .collect();
    assert!(
        review_threads.is_empty(),
        "no review-commits thread must start for exempted company PRs: {review_threads:?}"
    );
    for (pr_num, sha) in [(human_pr, &human_config_head), (bot_pr, &bot_config_head)] {
        assert!(
            github
                .statuses(COMPANY_REPO, sha)
                .iter()
                .any(|s| s["context"] == "instrukt/review" && s["state"] == "success"),
            "expected derived success status for {sha}"
        );
        assert!(
            github
                .reviews(COMPANY_REPO, pr_num)
                .iter()
                .any(|r| r["state"] == "APPROVED" && r["commit_id"] == sha.as_str()),
            "expected derived APPROVED review for PR #{pr_num}"
        );
    }

    let handed_over: Vec<String> = rt
        .fake()
        .threads()
        .into_iter()
        .filter(|thread| rt.fake().key(thread).contains("integrate"))
        .flat_map(|thread| {
            rt.input_log(&thread)
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .filter(|envelope| envelope["type"] == "runner.proposal_approved")
                .filter_map(|envelope| envelope["data"]["head"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(
        handed_over,
        vec![human_config_head],
        "only the trusted human's exempted config PR must wake the integrator on the same tick"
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
fn pull_request_notice_triggers_conditional_listing_read_and_records_cost() {
    use crate::fixtures::webhooks as hooks;

    let mut project = Reviewed::opted_in();
    let home = instrukt_core::home::Home::at_user_home(project.env.home().to_path_buf());
    instrukt_core::config::set_secret(&home, "GH_HOOK", hooks::SECRET).unwrap();
    let proj_yaml = project.root().join("instrukt.yaml");
    let mut text = std::fs::read_to_string(&proj_yaml).unwrap();
    text.push_str("webhooks:\n  github:\n    verify: github\n    secret: '${GH_HOOK}'\n");
    std::fs::write(&proj_yaml, text).unwrap();
    project.repo.commit("config: add github webhook");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    project
        .github
        .set_branch(REPOSITORY, "main", &project.repo.head());
    sync(&project.env, &project.repo);

    project.push("feature-a", "a.txt");
    project.open("feature-a", false);
    let t0: jiff::Timestamp = "2030-03-01T12:00:00Z".parse().unwrap();
    project.tick_at(t0);
    assert_eq!(project.rt.started_count(), 1);

    let machine = instrukt_core::machine::machine_id(&home)
        .unwrap()
        .as_str()
        .to_owned();
    let receiver = hooks::Receiver::start_for_env(&project.env, &machine, false);

    // Open a second PR and deliver a signed `pull_request` change notice.
    let second_head = project.push("feature-b", "b.txt");
    let pr2 = project.open("feature-b", false);
    let payload = serde_json::json!({
        "action": "opened",
        "number": pr2,
        "repository": {"full_name": REPOSITORY},
        "pull_request": {
            "number": pr2,
            "head": {"sha": second_head}
        }
    });
    let bytes = serde_json::to_vec(&payload).unwrap();
    let sig = hooks::signature(&bytes, hooks::SECRET);
    let (status, body) = receiver.request(
        "POST",
        "/hooks/inbound/project/demo/github",
        &bytes,
        &[
            ("X-Hub-Signature-256", &sig),
            ("X-GitHub-Event", "pull_request"),
        ],
    );
    assert_eq!(status, 202, "webhook rejected ({status}): {body}");

    let t_notice = t0 + jiff::SignedDuration::from_mins(2);
    let (charged_before, _) = outside_calls_for_caller(&project, t_notice, "runner.review.observe");
    let reqs_before = project.github.requests().len();

    // Between sweeps (+2m): the pull_request notice must trigger the open-PR
    // listing read and start reviewing PR 2 without waiting for the 30m sweep.
    project.tick_at(t_notice);
    assert_eq!(
        project.rt.started_count(),
        2,
        "PR 2 must start review immediately on pull_request notice"
    );
    let list_reads = project.github.requests()[reqs_before..]
        .iter()
        .filter(|req| req.method == "GET" && req.path == format!("/repos/{REPOSITORY}/pulls"))
        .count();
    assert_eq!(list_reads, 1, "exactly one open-PR listing page read owed");
    let (charged_after, _) = outside_calls_for_caller(&project, t_notice, "runner.review.observe");
    assert_eq!(
        charged_after - charged_before,
        1,
        "instrukt status --json must record exactly 1 charged open-PR listing page"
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
    let reqs_before = project.github.requests().len();

    // Advance past the 30m sweep interval with nothing changed on GitHub:
    // conditional ETag reads for both open-PR listing and eligible co-review
    // return 304 Not Modified -> 0 charged calls.
    project.tick_at(t1);

    let (obs_charged_after, obs_uncharged_after) =
        outside_calls_for_caller(&project, t1, "runner.review.observe");
    let new_reqs = &project.github.requests()[reqs_before..];
    let listing_hit = new_reqs
        .iter()
        .any(|r| r.method == "GET" && r.path == format!("/repos/{REPOSITORY}/pulls"));
    let coreview_hit = new_reqs
        .iter()
        .any(|r| r.method == "GET" && r.path.contains("/pulls/1/reviews"));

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

    let reqs_before = project.github.requests().len();
    project.tick_at(t0 + jiff::SignedDuration::from_mins(2));

    let list_reads = project.github.requests()[reqs_before..]
        .iter()
        .filter(|req| req.method == "GET" && req.path == format!("/repos/{REPOSITORY}/pulls"))
        .count();
    assert_eq!(
        list_reads, 0,
        "local verdict publication must use cached open-PR pages without re-listing pulls"
    );
    assert_eq!(
        project.github.reviews(REPOSITORY, pr).len(),
        1,
        "PR review must be published on the very next tick from cached pull pages"
    );
    let statuses = project.github.statuses(REPOSITORY, &head);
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
    let mut env = TestEnv::new();
    let github = FakeGitHub::start();
    github.add_repo(COMPANY_REPO);
    let rt = FakeRuntime::new(&env, "rt", false);
    global_layer_with(&env, "history: false", &[&rt], "ticks: off\n");
    github.configure(&env);
    env.set_env("GITHUB_TOKEN", "test-token");
    github.set_installation_permissions(
        REVIEWER_APP,
        serde_json::json!({
            "contents": "read",
            "pull_requests": "write",
            "statuses": "write",
            "issues": "write",
            "checks": "read"
        }),
    );
    if !allow_proposal_open {
        github.set_installation_permissions(
            PROJECT_APP,
            serde_json::json!({
                "contents": "read",
                "pull_requests": "read",
                "issues": "write",
                "checks": "read",
                "statuses": "read"
            }),
        );
    }

    let docs = docs_project(
        &env,
        "proposal-docs",
        &[
            (
                "instrukt.yaml",
                format!(
                    "schema_version: {}\nproject: proposal-docs\nmodules: {{todos: false}}\n",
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
    );
    sync(&env, &docs);

    let company = env.git_repo("company-acme");
    company.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\nreview: {{automatic: true}}\ngithub: {{repository: {COMPANY_REPO}}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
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
    github.set_branch(COMPANY_REPO, "main", &company.head());

    // Push a proposal branch and record its atomic local proposal entry.
    let knowledge_doc = "---\ndescription: Pricing rules.\n---\n\n# Pricing — Concept\n\n## What\n\nFrames cost 450.\n\n## Why\n\nShared pricing.\n";
    let updated_index = "compression: off\nexpanded: [project/company-acme/concept/company, project/company-acme/concept/pricing]\n";
    company.git(["checkout", "--quiet", "-b", "knowledge/pricing", "main"]);
    company.write("docs/project/concept/pricing.md", knowledge_doc);
    company.write("docs/project/index.yaml", updated_index);
    let proposal_sha = company.commit("docs: add pricing");
    company.git(["push", "--quiet", "origin", "knowledge/pricing"]);
    company.git(["checkout", "--quiet", "main"]);
    github.set_branch(COMPANY_REPO, "knowledge/pricing", &proposal_sha);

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
        github.pulls(COMPANY_REPO).len(),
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
    let reqs_before = github.requests().len();
    env.set_env(
        "INSTRUKT_NOW",
        &(t0 + jiff::SignedDuration::from_mins(2)).to_string(),
    );
    env.run(env.home(), ["tick"]).success();
    env.remove_env("INSTRUKT_NOW");

    let new_reqs = &github.requests()[reqs_before..];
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
        github.pulls(COMPANY_REPO).is_empty(),
        "unmet proposal readiness must not open a PR"
    );

    // Tick 2 (between sweeps, +2m): idle round must spend 0 GitHub calls instead
    // of re-asking proposal_readiness on every wake (`RV-3`).
    let reqs_before = github.requests().len();
    env.set_env(
        "INSTRUKT_NOW",
        &(t0 + jiff::SignedDuration::from_mins(2)).to_string(),
    );
    env.run(env.home(), ["tick"]).success();
    env.remove_env("INSTRUKT_NOW");
    let idle_reqs = &github.requests()[reqs_before..];
    assert!(
        idle_reqs.is_empty(),
        "unmet proposal readiness must stay quiet on idle rounds between sweeps: {idle_reqs:?}"
    );
}
