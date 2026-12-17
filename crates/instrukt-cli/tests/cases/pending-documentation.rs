//! The read side of pending documentation: `instrukt docs index|get` with
//! and without a todo's lens
//! (`docs/project/spec/feature/docs/pending-documentation.md`).
//!
//! The home is published by the real `instrukt sync`.

#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::common;
use crate::fixtures::documented;
use crate::fixtures::t3;
use common::{Repo, TestEnv};
use documented::{project, snippet, sync};
use instrukt_core::config::PROJECT_SCHEMA_VERSION;

/// Configured values inside the todos' planned blocks. `build-it`'s
/// resolves (the GitHub API address); `other-work`'s names nothing configured, so
/// resolving it would be refused with a notice and a failed read.
const BUILD_VALUE: &str = "github.api_url";
const OTHER_VALUE: &str = "no.such.setting";

/// Project `demo` publishing domain `acme` with pending material of two
/// todos, `build-it` and `other-work`: new snippets, a next version, a
/// retirement, and additions and a replacement inside a live snippet.
fn published_demo(env: &TestEnv) -> Repo {
    let live = snippet(
        "spec",
        "Live",
        "A live contract with pending additions.",
        "",
        &[],
        &format!(
            "The current text.\n\n<!-- planned:build-it -->\nAdded by build-it.\n\
             <!-- @config: {BUILD_VALUE} -->\n<!-- /planned:build-it -->\n\
             <!-- planned:other-work -->\nAdded by other-work.\n<!-- @config: {OTHER_VALUE} -->\n\
             <!-- /planned:other-work -->\n\n<!-- planned-change:build-it -->\n- field: current\n\
             <!-- change:build-it -->\n- field: replaced by build-it\n\
             <!-- /planned-change:build-it -->\n"
        ),
    );
    let reworked = snippet(
        "policy",
        "Reworked",
        "A live policy with a next version.",
        "",
        &[],
        "The current rules.\n",
    );
    let next = snippet(
        "policy",
        "Reworked",
        "A live policy with a next version.",
        "",
        &[],
        "The rules as build-it delivers them.\n",
    );
    let fresh = snippet(
        "spec",
        "Fresh",
        "A new contract build-it delivers.",
        "delivered_by: [build-it]\n",
        // Named only where the body is shown: a withheld snippet's
        // required reads are not named.
        &["- acme/spec/later"],
        "New with build-it.\n",
    );
    let later = snippet(
        "spec",
        "Later",
        "A new contract other-work delivers.",
        "delivered_by: [other-work]\n",
        &[],
        "New with other-work.\n",
    );
    let old = snippet(
        "concept",
        "Old",
        "A concept build-it retires.",
        "",
        &[],
        "Old.\n",
    );
    let demo = project(
        env,
        "demo",
        &[
            (
                "instrukt.yaml",
                format!(
                    "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
                ),
            ),
            ("docs/domain/acme/spec/live.md", live),
            ("docs/domain/acme/policy/reworked.md", reworked),
            ("docs/domain/acme/policy/reworked.build-it.md", next),
            ("docs/domain/acme/spec/fresh.md", fresh),
            ("docs/domain/acme/spec/later.md", later),
            ("docs/domain/acme/concept/old.md", old),
            ("docs/domain/acme/concept/old.build-it.md", String::new()),
        ],
    );
    sync(env, &demo);
    demo
}

/// Records the approved change `build-it` in `demo` through the real CLI,
/// with the T3 runtime fake and the GitHub fake at the network line. It adds
/// no worktree and records no delivery. The returned fakes stay alive for the
/// test's duration.
fn recorded_build_it(env: &TestEnv, demo: &Repo) -> (t3::FakeT3, common::github::FakeGitHub) {
    let runtime = t3::FakeT3::create(env);
    let github = crate::common::github::start();
    github.add_repo("acme/demo").unwrap();
    env.configure_github(&github);
    let file = env.instrukt_home().join("instrukt.yaml");
    let mut global = std::fs::read_to_string(&file).unwrap();
    global.push_str("runner: {runtime: t3}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n");
    std::fs::write(file, global).unwrap();
    demo.write("instrukt.yaml",&format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: true}}\ngithub: {{repository: acme/demo}}\nworkflow: {{domain: acme}}\n"));
    env.instrukt(demo.path())
        .env("GITHUB_TOKEN", "test-token")
        .args([
            "todo",
            "create",
            "build-it",
            "Prepare the new contract.",
            "--kind",
            "change",
            "--approved",
        ])
        .assert()
        .success();
    (runtime, github)
}

// spec: project/instrukt/spec/feature/docs/pending-documentation UC-PD1
#[test]
fn a_reader_of_the_current_contract_is_told_pending_changes_exist_and_who_owns_them() {
    let env = TestEnv::new();
    let demo = published_demo(&env);

    let listed = env.run(demo.path(), ["docs", "index"]).success();
    insta::assert_snapshot!(
        "index-marks-pending",
        common::mask_published_commits(&env.normalized_stdout(&listed))
    );

    let current = env
        .run(
            demo.path(),
            ["docs", "get", "acme/spec/live", "acme/policy/reworked"],
        )
        .success();
    insta::assert_snapshot!(
        "current-with-awareness",
        common::mask_published_commits(&env.normalized_stdout(&current))
    );
    // Hidden pending content is never resolved: the read succeeds with no
    // refusal notice (the snapshot).

    let withheld = env
        .run(demo.path(), ["docs", "get", "acme/spec/fresh"])
        .success();
    insta::assert_snapshot!(
        "pending-withheld",
        common::mask_published_commits(&env.normalized_stdout(&withheld))
    );
}

// spec: project/instrukt/spec/feature/docs/pending-documentation UC-PD2
#[test]
fn a_builder_reads_the_documentation_as_its_todo_will_deliver_it() {
    let env = TestEnv::new();
    let demo = published_demo(&env);

    let (runtime, github) = recorded_build_it(&env, &demo);
    let worktree = env.path("build-it-prepare");
    demo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        "build-it/prepare",
        worktree.to_str().unwrap(),
        "main",
    ]);
    let listed = env
        .run(demo.path(), ["docs", "index", "--target", "build-it"])
        .success();
    insta::assert_snapshot!(
        "index-for-a-todo",
        common::mask_published_commits(&env.normalized_stdout(&listed))
    );

    let lens = env
        .run(
            demo.path(),
            [
                "docs",
                "get",
                "--target",
                "build-it",
                "acme/spec/fresh",
                "acme/policy/reworked",
                "acme/spec/live",
                "acme/concept/old",
            ],
        )
        .success();
    insta::assert_snapshot!(
        "todo-lens",
        common::mask_published_commits(&env.normalized_stdout(&lens))
            .replace(&github.url(), "[GITHUB_API]")
    );
    // The lens's own material is read and its value resolved; another
    // todo's is never resolved, so the read succeeds without its refusal.

    let not_mine = env
        .run(
            demo.path(),
            ["docs", "get", "--target", "build-it", "acme/spec/later"],
        )
        .success();
    insta::assert_snapshot!(
        "other-todos-snippet-withheld",
        common::mask_published_commits(&env.normalized_stdout(&not_mine))
    );
    assert!(runtime.calls().is_empty());
}

// spec: project/instrukt/spec/feature/docs/pending-documentation UC-PD3
#[test]
fn a_lens_of_an_undelivered_todo_without_a_worktree_is_refused() {
    let env = TestEnv::new();
    let demo = published_demo(&env);
    let (_runtime, _github) = recorded_build_it(&env, &demo);

    let refused = env
        .run(
            demo.path(),
            ["docs", "get", "--target", "build-it", "acme/spec/live"],
        )
        .failure();
    insta::assert_snapshot!(
        "unresolved-workspace-refused",
        common::mask_published_commits(&env.normalized_stderr(&refused))
    );
    // The live snippet's current text in the main checkout is not shown in
    // the lens's place.
    assert_eq!(
        common::mask_published_commits(&env.normalized_stdout(&refused)),
        ""
    );
}
