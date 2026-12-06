//! `project/instrukt/spec/feature/runner/pull-request-review`: the current
//! head of every ready pull request from a project's trusted authors is
//! reviewed independently on instrukt's own initiative. The runner's tick
//! observes the fake GitHub's pull requests and asks for each owed review;
//! the review procedure's session starts on the fake runtime.
#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::fixtures::reviewed::{REPOSITORY, Reviewed};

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
    project.tick_at(later + jiff::SignedDuration::from_mins(1));
    assert_eq!(
        project.rt.started_count() + project.rt.sent_count("s1"),
        2,
        "the new head is asked for in its own right"
    );

    project.github.set_pull_draft(REPOSITORY, sketch, false);
    project.tick_at(later + jiff::SignedDuration::from_mins(2));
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
    use crate::common::TestEnv;
    use crate::common::github::{FakeGitHub, PullSeed};
    use crate::fixtures::documented::{project as docs_project, snippet, sync};
    use crate::fixtures::reviewed::REVIEWER_APP;
    use crate::fixtures::runtime::{FakeRuntime, global_layer_with};

    const COMPANY_REPO: &str = "acme/company";

    let mut env = TestEnv::new();
    let github = FakeGitHub::start();
    github.add_repo(COMPANY_REPO);
    let rt = FakeRuntime::new(&env, "rt", false);
    global_layer_with(
        &env,
        "events: true, todos: false, history: false",
        &[&rt],
        "ticks: off\n",
    );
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
                    "schema_version: {}\nproject: proposal-docs\nmodules: {{history: false, todos: false}}\n",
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
            "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{events: true, todos: false, history: false}}\nreview: {{automatic: true}}\ngithub: {{repository: {COMPANY_REPO}}}\n",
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
