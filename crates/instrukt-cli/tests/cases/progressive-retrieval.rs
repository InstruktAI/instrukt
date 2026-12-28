//! `instrukt docs index|get`
//! (`docs/project/spec/feature/docs/progressive-retrieval.md`).
//!
//! Every home is published by the real `instrukt sync` from temporary
//! project repositories (`support/documented.rs`).

#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::common;
use crate::fixtures::documented;
use common::{Repo, TestEnv};
use documented::{project, snippet, sync};
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use sha2::{Digest, Sha256};

const CARE: &str = "- acme/principle/care";
const RULES: &str = "- acme/policy/rules";
const TERMS: &str = "- acme/concept/terms";
const SYSTEM: &str = "- system";

/// Project `platform`, committed and published: it owns `system`, whose
/// index expands one spec that `acme`'s procedures read by domain name.
fn publish_system(env: &TestEnv) {
    let platform = project(
        env,
        "platform",
        &[
            (
                "docs/system/spec/ground.md",
                snippet(
                    "spec",
                    "Ground",
                    "What every domain stands on.",
                    "",
                    &[],
                    "### Detail\n\nThe ground.\n",
                ),
            ),
            (
                "docs/system/index.yaml",
                "compression: off\nexpanded: [system/spec/ground]\n".to_owned(),
            ),
        ],
    );
    sync(env, &platform);
}

/// Project `demo` with `files` committed, on a computer where `system` is
/// published.
fn demo_project(env: &TestEnv, files: &[(&str, String)]) -> Repo {
    publish_system(env);
    project(env, "demo", files)
}

/// What project `demo` documents: three domains (`acme` and `beta` with an
/// index, `gamma` without) and two local snippets.
fn demo_files() -> Vec<(&'static str, String)> {
    vec![
        (
            "docs/domain/acme/principle/care.md",
            snippet("principle", "Care", "Why care matters.", "", &[], "Care.\n"),
        ),
        (
            "docs/domain/acme/policy/rules.md",
            snippet(
                "policy",
                "Rules",
                "The rules of the work.",
                "",
                &[CARE],
                "Follow the rules.\n\n\
                 A reference is written `@docs/project/design/y.md`, for example:\n\n\
                 ```\n- @~/.instrukt/docs/acme/principle/care.md\n```\n",
            ),
        ),
        (
            "docs/domain/acme/concept/terms.md",
            snippet(
                "concept",
                "Terms",
                "The words used.",
                "",
                &[CARE],
                "Terms.\n",
            ),
        ),
        (
            "docs/domain/acme/procedure/work.md",
            snippet(
                "procedure",
                "Work",
                "How the work is done.",
                "activation_trigger: When work arrives.\n",
                &[RULES, SYSTEM],
                "Work.\n",
            ),
        ),
        (
            "docs/domain/acme/procedure/start.md",
            snippet(
                "procedure",
                "Start",
                "Starts a session.",
                "role: starter\n",
                &[RULES, TERMS, SYSTEM],
                "Start.\n",
            ),
        ),
        (
            "docs/domain/acme/procedure/greet.md",
            snippet(
                "procedure",
                "Greet",
                "Greets a newcomer.",
                "activation_trigger: When someone arrives.\n",
                &[],
                "Greet.\n",
            ),
        ),
        (
            "docs/domain/acme/index.yaml",
            "description: How acme works.\ncompression: off\nexpanded: [acme/procedure/work]\n\
             listed: [acme/concept/terms]\n"
                .to_owned(),
        ),
        (
            "docs/domain/beta/spec/thing.md",
            snippet(
                "spec",
                "Thing",
                "What a thing is.",
                "",
                &[],
                "### Detail\n\nA thing.\n",
            ),
        ),
        (
            "docs/domain/beta/index.yaml",
            "description: What beta holds.\ncompression: off\nexpanded: [beta/spec/thing]\n"
                .to_owned(),
        ),
        (
            "docs/domain/gamma/concept/loose.md",
            snippet("concept", "Loose", "Not on any map.", "", &[], "Loose.\n"),
        ),
        (
            "docs/project/spec/feature/x.md",
            snippet(
                "spec",
                "X",
                "The x feature.",
                "",
                &["- project/demo/design/y"],
                "The x feature.\n",
            ),
        ),
        (
            "docs/project/design/y.md",
            snippet("design", "Y", "How y is built.", "", &[], "Y.\n"),
        ),
    ]
}

/// Project `demo`, committed and published.
fn published_demo(env: &TestEnv) -> Repo {
    let demo = demo_project(env, &demo_files());
    sync(env, &demo);
    demo
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR1
#[test]
fn an_agent_lists_what_its_task_concerns_and_reads_only_what_it_selects() {
    let env = TestEnv::new();
    let demo = published_demo(&env);

    let listed = env
        .run(
            demo.path(),
            [
                "docs",
                "index",
                "--domain",
                "acme",
                "--areas",
                "policy,procedure",
            ],
        )
        .success();
    insta::assert_snapshot!(
        "filtered-index",
        common::mask_published_commits(&env.normalized_stdout(&listed))
    );

    // Retrieval serves the published contract, not the author’s working copy.
    demo.write(
        "docs/domain/acme/procedure/work.md",
        "unpublished replacement\n",
    );
    let read = env
        .run(demo.path(), ["docs", "get", "acme/procedure/work"])
        .success();
    insta::assert_snapshot!(
        "procedure-with-reads-not-loaded",
        common::mask_published_commits(&env.normalized_stdout(&read))
    );

    // A required read that was asked for is loaded, not listed; the
    // stripped section shows the read pipeline.
    let both = env
        .run(
            demo.path(),
            ["docs", "get", "acme/policy/rules", "acme/principle/care"],
        )
        .success();
    insta::assert_snapshot!(
        "policy-with-its-read",
        common::mask_published_commits(&env.normalized_stdout(&both))
    );
}

#[test]
fn an_agent_sees_its_own_project_and_reads_another_projects_local_documentation() {
    let env = TestEnv::new();
    let demo = published_demo(&env);
    let other = project(
        &env,
        "other",
        &[(
            "docs/project/concept/notes.md",
            snippet("concept", "Notes", "Other's notes.", "", &[], "Notes.\n"),
        )],
    );
    sync(&env, &other);

    let in_demo = env.run(demo.path(), ["docs", "index"]).success();
    insta::assert_snapshot!(
        "default-index-in-a-project",
        common::mask_published_commits(&env.normalized_stdout(&in_demo))
    );

    let outside = env.path("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let published_only = env.run(&outside, ["docs", "index"]).success();
    insta::assert_snapshot!(
        "default-index-outside-projects",
        common::mask_published_commits(&env.normalized_stdout(&published_only))
    );

    let others = env
        .run(&outside, ["docs", "index", "--project", "other"])
        .success();
    insta::assert_snapshot!(
        "other-project-index",
        common::mask_published_commits(&env.normalized_stdout(&others))
    );

    let read = env
        .run(&outside, ["docs", "get", "project/other/concept/notes"])
        .success();
    insta::assert_snapshot!(
        "other-project-local-read",
        common::mask_published_commits(&env.normalized_stdout(&read))
    );

    let local = env
        .run(demo.path(), ["docs", "get", "project/demo/spec/feature/x"])
        .success();
    insta::assert_snapshot!(
        "own-local-read",
        common::mask_published_commits(&env.normalized_stdout(&local))
    );
}

#[test]
fn an_agent_is_warned_when_main_is_ahead_of_what_was_published() {
    let env = TestEnv::new();
    let demo = published_demo(&env);
    let published = demo.head();
    demo.write("README.md", "more\n");
    let main = demo.commit("docs: more");

    let listed = env
        .run(demo.path(), ["docs", "index", "--domain", "beta"])
        .success();
    let listed = common::mask_published_commits(&env.normalized_stdout(&listed))
        .replace(&main, "[MAIN]")
        .replace(&published, "[PUBLISHED]");
    insta::assert_snapshot!("index-behind-main", listed);

    let read = env
        .run(demo.path(), ["docs", "get", "beta/spec/thing"])
        .success();
    let read = common::mask_published_commits(&env.normalized_stdout(&read))
        .replace(&main, "[MAIN]")
        .replace(&published, "[PUBLISHED]");
    insta::assert_snapshot!("get-behind-main", read);
}

#[test]
fn an_agent_asking_for_what_is_not_there_is_told_so() {
    let env = TestEnv::new();
    let cwd = env.path("");

    let nothing = env.run(&cwd, ["docs", "index"]).success();
    insta::assert_snapshot!(
        "nothing-published-index",
        common::mask_published_commits(&env.normalized_stdout(&nothing))
    );
    let unpublished = env
        .run(&cwd, ["docs", "get", "acme/policy/rules"])
        .failure();
    insta::assert_snapshot!(
        "nothing-published-get",
        common::mask_published_commits(&env.normalized_stderr(&unpublished))
    );

    let demo = published_demo(&env);
    let unknown = env
        .run(
            demo.path(),
            ["docs", "get", "acme/policy/rules", "acme/policy/none"],
        )
        .failure();
    assert!(
        unknown.get_output().stdout.is_empty(),
        "known ids are not rendered"
    );
    insta::assert_snapshot!(
        "unknown-id",
        common::mask_published_commits(&env.normalized_stderr(&unknown))
    );

    let domain = env
        .run(
            demo.path(),
            ["docs", "index", "--domain", "acme", "--domain", "delta"],
        )
        .failure();
    insta::assert_snapshot!(
        "unknown-domain",
        common::mask_published_commits(&env.normalized_stderr(&domain))
    );

    let nobody = env
        .run(demo.path(), ["docs", "index", "--project", "nobody"])
        .success();
    insta::assert_snapshot!(
        "unknown-project",
        common::mask_published_commits(&env.normalized_stdout(&nobody))
    );

    std::fs::remove_file(env.instrukt_home().join("docs/project/demo/design/y.md")).unwrap();
    let missing = env
        .run(demo.path(), ["docs", "get", "project/demo/design/y"])
        .failure();
    insta::assert_snapshot!(
        "missing-local-file",
        common::mask_published_commits(&env.normalized_stderr(&missing))
    );
}

/// A shared dependency graph read as design context and as an executable procedure.
fn published_closures(env: &TestEnv) -> Repo {
    let mut files = demo_files();
    files.extend([
        (
            "docs/domain/acme/spec/coming.md",
            snippet(
                "spec",
                "Coming",
                "Not delivered yet.",
                "delivered_by: [build-coming]\n",
                &[],
                "Soon.\n",
            ),
        ),
        (
            "docs/project/design/overview.md",
            snippet(
                "design",
                "Overview",
                "How acme fits together.",
                "",
                &[
                    RULES,
                    TERMS,
                    SYSTEM,
                    "- beta",
                    "- acme/spec/coming",
                    "- elsewhere/spec/absent",
                ],
                "Overview.\n",
            ),
        ),
        (
            "docs/project/procedure/blocked.md",
            snippet(
                "procedure",
                "Blocked",
                "Cannot start yet.",
                "role: blocked\n",
                &["- project/demo/design/overview"],
                "Wait.\n",
            ),
        ),
        (
            "docs/project/procedure/broken.md",
            snippet(
                "procedure",
                "Broken",
                "Requires what is not published.",
                "activation_trigger: When broken.\n",
                &["- elsewhere/spec/absent"],
                "No.\n",
            ),
        ),
        (
            "instrukt.yaml",
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
            ),
        ),
    ]);
    let absent = env.instrukt_home().join("docs/elsewhere/spec/absent.md");
    std::fs::create_dir_all(absent.parent().unwrap()).unwrap();
    std::fs::write(&absent, "published elsewhere\n").unwrap();
    let demo = demo_project(env, &files);
    sync(env, &demo);
    std::fs::remove_file(&absent).unwrap();
    demo
}

fn refused_closure(env: &TestEnv, demo: &Repo, id: &str) -> String {
    let refused = env
        .run(demo.path(), ["docs", "get", "--closure", id])
        .failure();
    assert!(refused.get_output().stdout.is_empty(), "{id}");
    common::mask_published_commits(&env.normalized_stderr(&refused))
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR2
#[test]
fn an_agent_reads_design_context_but_cannot_start_its_blocked_procedure() {
    let env = TestEnv::new();
    let demo = published_closures(&env);
    let overview = env
        .run(
            demo.path(),
            ["docs", "get", "--closure", "project/demo/design/overview"],
        )
        .success();
    insta::assert_snapshot!(
        "closure-of-an-overview",
        common::mask_published_commits(&env.normalized_stdout(&overview))
    );
    insta::assert_snapshot!(
        "closure-refused-pending",
        refused_closure(&env, &demo, "project/demo/procedure/blocked")
    );
}

// Unreadable requirements take a different failure path from pending snippets.
#[test]
fn a_closure_whose_required_read_cannot_be_read_is_refused_naming_it() {
    let env = TestEnv::new();
    let demo = published_closures(&env);
    insta::assert_snapshot!(
        "closure-refused-unreadable",
        refused_closure(&env, &demo, "project/demo/procedure/broken")
    );
}

// Argument validation is independent of dependency traversal.
#[test]
fn a_closure_is_read_for_exactly_one_snippet() {
    let env = TestEnv::new();
    let demo = published_demo(&env);
    let two = env
        .run(
            demo.path(),
            [
                "docs",
                "get",
                "--closure",
                "acme/procedure/start",
                "acme/procedure/work",
            ],
        )
        .failure();
    insta::assert_snapshot!(
        "closure-of-two-ids",
        common::mask_published_commits(&env.normalized_stderr(&two))
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR4
#[test]
fn an_agent_reads_a_domain_with_what_it_shows_in_full_and_what_it_lists() {
    let env = TestEnv::new();
    crate::fixtures::t3::FakeT3::create(&env);
    common::t3_readiness::configure(
        &env,
        vec![common::t3_readiness::provider("codex", "codex", true)],
        serde_json::json!({}),
    );
    let demo = published_demo(&env);
    // Global instructions are rendered by the owner of system doctrine.
    env.run(&env.path("platform"), ["sync"]).success();
    let global = std::fs::read_to_string(env.home().join(".codex/AGENTS.md")).unwrap();
    insta::assert_snapshot!("domain-global-instructions", global);

    // `acme` expands `work`, which requires `rules` (requiring `care`) and
    // domain `system`; it lists `terms` and has the triggered `greet`.
    let read = env
        .run(demo.path(), ["docs", "get", "--domain", "acme"])
        .success();
    insta::assert_snapshot!(
        "domain-read",
        common::mask_published_commits(&env.normalized_stdout(&read))
    );

    let read = env
        .run(demo.path(), ["docs", "get", "--domain", "gamma"])
        .success();
    insta::assert_snapshot!(
        "domain-without-index",
        common::mask_published_commits(&env.normalized_stdout(&read))
    );
}

#[test]
fn an_agent_reading_a_reserved_name_as_a_domain_is_told_the_valid_ones() {
    let env = TestEnv::new();
    let demo = published_demo(&env);

    let reserved = env
        .run(demo.path(), ["docs", "get", "--domain", "project"])
        .failure();
    insta::assert_snapshot!(
        "domain-reserved",
        common::mask_published_commits(&env.normalized_stderr(&reserved))
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR7
#[test]
fn an_agent_finds_where_a_domain_is_authored() {
    let env = TestEnv::new();
    let demo = demo_project(&env, &demo_files());
    demo.git([
        "remote",
        "add",
        "origin",
        "https://example.invalid/demo/docs.git",
    ]);
    sync(&env, &demo);

    let listed = env
        .run(
            demo.path(),
            ["docs", "index", "--domain", "beta", "--domain", "acme"],
        )
        .success();
    insta::assert_snapshot!(
        "domain-sources",
        common::mask_published_commits(&env.normalized_stdout(&listed))
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR8
#[test]
fn an_agent_finds_the_file_behind_a_snippet_it_read() {
    let env = TestEnv::new();
    published_demo(&env);
    let outside = env.path("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();

    let read = env
        .run(&outside, ["docs", "get", "beta/spec/thing"])
        .success();
    insta::assert_snapshot!(
        "snippet-source",
        common::mask_published_commits(&env.normalized_stdout(&read))
    );
}

const RUNTIMES: &str = "schema_version: 19\nrunner: {runtime: t3}\n";

/// A machine whose runtime mapping knows one agent CLI.
fn machine(env: &TestEnv) {
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(env.instrukt_home().join("instrukt.yaml"), RUNTIMES).unwrap();
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR3
#[test]
fn each_agent_reads_the_value_of_its_own_session_when_it_reads() {
    let mut env = TestEnv::new();
    machine(&env);
    let procedure = snippet(
        "procedure",
        "Report",
        "Reports into the session.",
        "",
        &[],
        // A structured value prints as YAML, as `instrukt config get` does.
        "Your session:\n\n<!-- @config: runtime.session_id -->\n\nThe modules:\n\n\
         <!-- @config: modules -->\n\nThen report.\n",
    );
    // Read outside every runtime session, and naming nothing configured.
    let fragile = snippet(
        "procedure",
        "Fragile",
        "Asks for values it cannot have.",
        "",
        &[],
        "Before.\n\n<!-- @config: runtime.session_id -->\n\n<!-- @config: no.such.setting -->\n\n\
         After.\n",
    );
    let demo = project(
        &env,
        "demo",
        &[
            ("docs/domain/acme/procedure/report.md", procedure.clone()),
            ("docs/domain/acme/procedure/fragile.md", fragile),
        ],
    );
    sync(&env, &demo);

    env.set_env("T3CODE_THREAD_ID", "session-one");
    let first = env
        .run(demo.path(), ["docs", "get", "acme/procedure/report"])
        .success();
    insta::assert_snapshot!(
        "first-session",
        common::mask_published_commits(&env.normalized_stdout(&first))
    );
    env.set_env("T3CODE_THREAD_ID", "session-two");
    let second = env
        .run(demo.path(), ["docs", "get", "acme/procedure/report"])
        .success();
    insta::assert_snapshot!(
        "second-session",
        common::mask_published_commits(&env.normalized_stdout(&second))
    );

    let published =
        std::fs::read_to_string(env.instrukt_home().join("docs/acme/procedure/report.md")).unwrap();
    assert_eq!(
        published, procedure,
        "the published procedure keeps the request"
    );
    env.remove_env("T3CODE_THREAD_ID");
    let failed = env
        .run(demo.path(), ["docs", "get", "acme/procedure/fragile"])
        .failure();
    insta::assert_snapshot!(
        "unresolved-values",
        common::mask_published_commits(&env.normalized_stdout(&failed))
    );

    let marker = env.path("command-ran");
    let runs = |title: &str| {
        snippet(
            "procedure",
            title,
            "Tries to run a command.",
            "",
            &[],
            &format!(
                "Before.\n\n<!-- @exec: touch {} -->\n\nAfter.\n",
                marker.display()
            ),
        )
    };
    demo.write("docs/domain/acme/procedure/runs.md", &runs("Runs"));
    demo.commit("docs: invalid command");
    let refused = env.run(demo.path(), ["sync"]).failure();
    insta::assert_snapshot!(
        "command-refused-at-publication",
        format!(
            "{}{}",
            common::mask_published_commits(&env.normalized_stdout(&refused)),
            common::mask_published_commits(&env.normalized_stderr(&refused))
        )
        .replace(&demo.head(), "[SHA]")
    );
    assert!(
        !env.instrukt_home()
            .join("docs/acme/procedure/runs.md")
            .exists()
    );

    // A leftover directive in the published store is inert at read, even
    // though current publication refuses to introduce one.
    demo.write(
        "docs/domain/acme/procedure/runs.md",
        &snippet("procedure", "Runs", "Runs nothing.", "", &[], "Nothing.\n"),
    )
    .write(
        "docs/project/procedure/later.md",
        &snippet(
            "procedure",
            "Later",
            "Written after publication.",
            "",
            &[],
            "Nothing yet.\n",
        ),
    );
    demo.commit("docs: no commands");
    sync(&env, &demo);
    demo.write("docs/project/procedure/later.md", &runs("Later"));
    std::fs::write(
        env.instrukt_home()
            .join("docs/project/demo/procedure/later.md"),
        runs("Later"),
    )
    .unwrap();
    let read = env
        .run(demo.path(), ["docs", "get", "project/demo/procedure/later"])
        .success();
    assert!(!marker.exists(), "the leftover command never ran");
    insta::assert_snapshot!(
        "leftover-command-inert",
        common::mask_published_commits(&env.normalized_stdout(&read))
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR10
#[test]
fn agents_read_compressed_domain_values_in_their_own_sessions() {
    let mut env = TestEnv::new();
    machine(&env);
    let source = snippet(
        "procedure",
        "Report",
        "Reports into the session.",
        "",
        &[],
        "Your session:\n\n<!-- @config: runtime.session_id -->\n\nThen report.\n",
    );
    let digest = hex::encode(Sha256::digest(
        source
            .strip_prefix("---\n")
            .unwrap()
            .split_once("\n---\n")
            .unwrap()
            .1
            .as_bytes(),
    ));
    let compressed = format!(
        "---\nsource_sha256: {digest}\nmodel: test-model\n---\n- MUST report in this session:\n\n<!-- @config: runtime.session_id -->\n"
    );
    let repo = project(
        &env,
        "demo",
        &[
            ("docs/domain/acme/procedure/report.md", source),
            (
                "docs/domain/acme/index.yaml",
                "description: Acme.\nexpanded: [acme/procedure/report]\n".to_owned(),
            ),
            (
                "docs/_compressed/domain/acme/procedure/report.md",
                compressed,
            ),
        ],
    );
    sync(&env, &repo);
    env.set_env("T3CODE_THREAD_ID", "session-one");
    let first = env
        .run(repo.path(), ["docs", "get", "--domain", "acme"])
        .success();
    env.set_env("T3CODE_THREAD_ID", "session-two");
    let second = env
        .run(repo.path(), ["docs", "get", "--domain", "acme"])
        .success();
    let direct = env
        .run(repo.path(), ["docs", "get", "acme/procedure/report"])
        .success();
    insta::assert_snapshot!(
        "compressed_domain_values",
        format!(
            "FIRST\n{}\nSECOND\n{}\nDIRECT\n{}",
            common::mask_published_commits(&env.normalized_stdout(&first)),
            common::mask_published_commits(&env.normalized_stdout(&second)),
            common::mask_published_commits(&env.normalized_stdout(&direct))
        )
    );
}

#[test]
fn each_agent_reads_the_value_of_the_project_it_stands_in() {
    let env = TestEnv::new();
    let procedure = snippet(
        "procedure",
        "Verify",
        "Names the current project.",
        "",
        &[],
        "Project identity:\n\n<!-- @config: project -->\n",
    );
    let demo = project(
        &env,
        "demo",
        &[("docs/domain/acme/procedure/verify.md", procedure)],
    );
    demo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\n"),
    );
    demo.commit("chore: project configuration");
    sync(&env, &demo);
    let other = project(&env, "other", &[]);
    other.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: other\n"),
    );

    let in_demo = env
        .run(demo.path(), ["docs", "get", "acme/procedure/verify"])
        .success();
    insta::assert_snapshot!(
        "value-of-demo",
        common::mask_published_commits(&env.normalized_stdout(&in_demo))
    );
    let in_other = env
        .run(other.path(), ["docs", "get", "acme/procedure/verify"])
        .success();
    insta::assert_snapshot!(
        "value-of-other",
        common::mask_published_commits(&env.normalized_stdout(&in_other))
    );

    // Outside every project the global layer alone answers, and it has no
    // project identity.
    let outside = env.path("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let refused = env
        .run(&outside, ["docs", "get", "acme/procedure/verify"])
        .failure();
    insta::assert_snapshot!(
        "value-outside-projects",
        common::mask_published_commits(&env.normalized_stdout(&refused))
    );
}

/// Publish linked references in both a domain and the project position.
fn published_linked_demo(env: &TestEnv) -> Repo {
    let mut files = demo_files();
    for (path, content) in &mut files {
        if *path == "docs/domain/acme/policy/rules.md" {
            *content = content.replace(
                "- acme/principle/care\n",
                "- [acme/principle/care](../principle/care.md)\n",
            );
            content.push_str(
                "\n[Guide](https://example.test/guide)\n\n## See Also\n\n\
                 - [acme/principle/care](../principle/care.md)\n\n\
                 ```markdown\n## See Also\n- [acme/principle/care](../principle/care.md)\n```\n\n\
                 `- [acme/principle/care](../principle/care.md)`\n",
            );
        }
        if *path == "docs/project/spec/feature/x.md" {
            *content = content.replace(
                "- project/demo/design/y\n",
                "- [project/demo/design/y](../../design/y.md)\n",
            );
            content.push_str("\n## See Also\n\n- [project/demo/design/y](../../design/y.md)\n");
        }
    }
    files.push((
        "docs/project/index.yaml",
        "compression: off\nexpanded: [project/demo/spec/feature/x]\n".to_owned(),
    ));
    let demo = demo_project(env, &files);
    sync(env, &demo);
    demo
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR9
#[test]
fn linked_references_render_as_ids_in_a_closure_and_agent_instructions() {
    let mut env = TestEnv::new();
    // The hook sections call the built `instrukt` by name.
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_instrukt"))
        .parent()
        .unwrap();
    let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
    env.set_env("PATH", &path);
    let demo = published_linked_demo(&env);

    let read = env
        .run(
            demo.path(),
            ["docs", "get", "acme/procedure/start", "--closure"],
        )
        .success();
    insta::assert_snapshot!(
        "linked-closure",
        common::mask_published_commits(&env.normalized_stdout(&read))
    );

    env.run(demo.path(), ["hooks", "install"]).success();
    demo.commit("instructions");
    env.finished_hook_run(demo.path(), instrukt_core::repository::Hook::PostCommit);
    let agents = demo.git(["show", "HEAD:AGENTS.md"]);
    insta::assert_snapshot!(
        "linked-root-agents",
        common::mask_published_commits(&env.normalized_text(&agents))
    );
}

#[test]
fn project_reads_keep_published_bodies_and_checkout_provenance_after_checkout_edits() {
    let env = TestEnv::new();
    let demo = published_demo(&env);
    let args = ["docs", "get", "project/demo/spec/feature/x", "--closure"];
    let before = env.run(env.home(), args).success();
    let expected = before.get_output().stdout.clone();
    demo.write(
        "docs/project/spec/feature/x.md",
        "uncommitted replacement\n",
    )
    .write("docs/project/design/y.md", "uncommitted dependency\n");
    let edited = env.run(demo.path(), args).success();
    assert_eq!(edited.get_output().stdout, expected);
    std::fs::remove_dir_all(demo.path().join("docs/project")).unwrap();
    let removed = env.run(env.home(), args).success();
    assert_eq!(removed.get_output().stdout, expected);
    insta::assert_snapshot!(
        "project-store-with-source",
        common::mask_published_commits(&env.normalized_stdout(&removed))
    );
}

/// A reader compares revisions to know whether what it read is current, so
/// a change it would not see in the text has to show, and a difference
/// between two callers must not.
#[test]
fn a_closure_states_another_revision_only_when_what_it_covers_was_changed() {
    let mut env = TestEnv::new();
    machine(&env);
    let rule = |title: &str, body: &str| snippet("policy", title, "A rule.", "", &[], body);
    let platform = project(
        &env,
        "platform",
        &[
            (
                "docs/system/index.yaml",
                "compression: off\nexpanded:\n  - system/policy/core\n".to_owned(),
            ),
            ("docs/system/policy/core.md", rule("Core", "Follow core.\n")),
            (
                "docs/domain/acme/index.yaml",
                "description: Acme work.\nskill: false\n".to_owned(),
            ),
            (
                "docs/domain/acme/policy/unrelated.md",
                rule("Unrelated", "Sweep the floor.\n"),
            ),
            (
                "docs/domain/acme/procedure/run.md",
                snippet(
                    "procedure",
                    "Run",
                    "Run the work.",
                    "",
                    &["- system"],
                    "Report in session:\n\n<!-- @config: runtime.session_id -->\n",
                ),
            ),
        ],
    );
    sync(&env, &platform);
    let closure = |env: &TestEnv| {
        common::lossy_stdout(
            &env.run(
                platform.path(),
                ["docs", "get", "acme/procedure/run", "--closure"],
            )
            .success(),
        )
    };
    let revision = |text: &str| {
        crate::fixtures::corrected::returned(text)
            .unwrap()
            .to_owned()
    };
    env.set_env("T3CODE_THREAD_ID", "one");
    let first = closure(&env);
    env.set_env("T3CODE_THREAD_ID", "two");
    let other_caller = closure(&env);
    assert_ne!(other_caller, first);
    assert_eq!(revision(&other_caller), revision(&first));

    platform.write(
        "docs/domain/acme/policy/unrelated.md",
        &rule("Unrelated", "Sweep the yard.\n"),
    );
    platform.commit("docs: change a rule the procedure does not require");
    sync(&env, &platform);
    assert_eq!(closure(&env), other_caller);

    platform.write(
        "docs/system/policy/core.md",
        &rule("Core", "Follow the corrected core.\n"),
    );
    platform.commit("docs: correct a rule every session already holds");
    sync(&env, &platform);
    let corrected = closure(&env);
    // The rendering omits that rule, so only the stated revision differs.
    assert_ne!(revision(&corrected), revision(&first));
    assert_eq!(
        corrected.replace(&revision(&corrected), &revision(&first)),
        other_caller
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR14
#[test]
fn closure_renders_compressed_units_and_omits_ambient_system_while_direct_reads_stay_prose() {
    let mut env = TestEnv::new();
    machine(&env);

    let unit_for = |doc: &str, body: &str| {
        let prose = doc.split_once("\n---\n").unwrap().1;
        let digest = hex::encode(Sha256::digest(prose.as_bytes()));
        format!("---\nsource_sha256: {digest}\nmodel: test-model\n---\n{body}")
    };

    let ground = snippet(
        "principle",
        "Ground",
        "Transitive ambient ground.",
        "",
        &[],
        "Stand on ground.\n",
    );
    let core = snippet(
        "policy",
        "Core",
        "Ambient baseline policy.",
        "",
        &["- system/principle/ground"],
        "Follow core.\n",
    );
    let extra = snippet(
        "policy",
        "Extra",
        "Non-ambient listed system policy.",
        "",
        &[],
        "Apply extra when needed.\n",
    );
    let audit = snippet(
        "procedure",
        "Audit",
        "Audit system doctrine.",
        "",
        &["- system/policy/core"],
        "Run the audit.\n",
    );
    let doctrine = snippet(
        "policy",
        "Doctrine",
        "On-demand general doctrine.",
        "",
        &[],
        "Follow general doctrine.\n",
    );
    let platform = project(
        &env,
        "platform",
        &[
            (
                "docs/system/index.yaml",
                "compression: baseline\nexpanded:\n  - system/policy/core\nlisted:\n  - system/policy/extra\n".to_owned(),
            ),
            ("docs/system/principle/ground.md", ground.clone()),
            ("docs/system/policy/core.md", core.clone()),
            ("docs/system/policy/extra.md", extra),
            ("docs/system/procedure/audit.md", audit),
            (
                "docs/_compressed/system/principle/ground.md",
                unit_for(&ground, "- MUST stand on ground\n"),
            ),
            (
                "docs/_compressed/system/policy/core.md",
                unit_for(&core, "- MUST follow core\n"),
            ),
            (
                "docs/domain/general/index.yaml",
                "description: Shared operating doctrine.\ncompression: baseline\nexpanded:\n  - general/policy/doctrine\n".to_owned(),
            ),
            ("docs/domain/general/policy/doctrine.md", doctrine.clone()),
            (
                "docs/_compressed/domain/general/policy/doctrine.md",
                unit_for(&doctrine, "- MUST follow general doctrine\n"),
            ),
        ],
    );
    sync(&env, &platform);

    let rules = snippet(
        "policy",
        "Rules",
        "Domain rules with session config.",
        "",
        &[],
        "Report in session:\n\n<!-- @config: runtime.session_id -->\n",
    );
    let local = snippet(
        "policy",
        "Local",
        "Project local policy.",
        "",
        &[],
        "Follow local rules.\n",
    );
    let run = snippet(
        "procedure",
        "Run",
        "Run domain work.",
        "",
        &[
            "- system",
            "- system/policy/extra",
            "- general",
            "- acme/policy/rules",
            "- project/demo/policy/local",
        ],
        "Execute the run.\n",
    );
    let demo = project(
        &env,
        "demo",
        &[
            (
                "docs/domain/acme/index.yaml",
                "description: Acme.\ncompression: baseline\nexpanded:\n  - acme/policy/rules\n"
                    .to_owned(),
            ),
            ("docs/domain/acme/policy/rules.md", rules.clone()),
            (
                "docs/_compressed/domain/acme/policy/rules.md",
                unit_for(
                    &rules,
                    "- MUST report in:\n\n<!-- @config: runtime.session_id -->\n",
                ),
            ),
            (
                "docs/project/index.yaml",
                "compression: baseline\nexpanded:\n  - project/demo/policy/local\n".to_owned(),
            ),
            ("docs/project/policy/local.md", local.clone()),
            ("docs/project/procedure/run.md", run),
            (
                "docs/_compressed/project/policy/local.md",
                unit_for(&local, "- MUST follow local rules\n"),
            ),
        ],
    );
    sync(&env, &demo);

    env.set_env("T3CODE_THREAD_ID", "closure-session");
    let project_closure = env
        .run(
            demo.path(),
            ["docs", "get", "--closure", "project/demo/procedure/run"],
        )
        .success();
    let system_closure = env
        .run(
            demo.path(),
            ["docs", "get", "--closure", "system/procedure/audit"],
        )
        .success();
    let direct_read = env
        .run(demo.path(), ["docs", "get", "acme/policy/rules"])
        .success();

    // Damage the published domain unit behind a symlink: closure emits a header
    // warning and degrades that snippet to prose while local stays compressed.
    let home_unit = env
        .instrukt_home()
        .join("docs/acme/_compressed/policy/rules.md");
    let outside = env.path("outside-unit.md");
    std::fs::write(&outside, "- escaped\n").unwrap();
    std::fs::remove_file(&home_unit).unwrap();
    std::os::unix::fs::symlink(&outside, &home_unit).unwrap();
    let degraded_closure = env
        .run(
            demo.path(),
            ["docs", "get", "--closure", "project/demo/procedure/run"],
        )
        .success();

    insta::assert_snapshot!(
        "compressed-closure-and-ambient-omission",
        format!(
            "PROJECT_CLOSURE\n{}\nSYSTEM_CLOSURE\n{}\nDIRECT_READ\n{}\nDEGRADED_CLOSURE\n{}",
            common::mask_published_commits(&env.normalized_stdout(&project_closure)),
            common::mask_published_commits(&env.normalized_stdout(&system_closure)),
            common::mask_published_commits(&env.normalized_stdout(&direct_read)),
            common::mask_published_commits(&env.normalized_stdout(&degraded_closure)),
        )
    );
}

// A requested dropped entry differs from an entirely unknown ID.
#[test]
fn docs_get_reports_why_a_requested_published_entry_was_dropped() {
    let env = TestEnv::new();
    let demo = project(
        &env,
        "demo",
        &[(
            "docs/domain/acme/procedure/respond.md",
            snippet(
                "procedure",
                "Respond",
                "Respond to a request.",
                "",
                &[],
                "Respond.\n",
            ),
        )],
    );
    sync(&env, &demo);
    let path = env.instrukt_home().join("state/index.yaml");
    let mut index: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let id = "acme/procedure/respond";
    let entry = index["snippets"]
        .as_sequence_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["id"].as_str() == Some(id))
        .unwrap();
    entry.as_mapping_mut().unwrap().remove("description");
    std::fs::write(&path, serde_yaml_ng::to_string(&index).unwrap()).unwrap();

    let shown = env
        .run(demo.path(), ["docs", "get", id, "acme/procedure/unknown"])
        .failure();
    insta::assert_snapshot!(
        "requested-dropped-and-unknown-entry",
        common::mask_published_commits(&env.normalized_stderr(&shown))
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR15
#[test]
fn retrieval_gates_snippets_by_visibility_and_caller_relationship() {
    let mut env = TestEnv::new();
    machine(&env);
    let platform = project(
        &env,
        "platform",
        &[
            (
                "docs/domain/ops/index.yaml",
                "description: Ops.\ncompression: off\nskill: false\nexpanded:\n  - ops/policy/loc\n  - ops/policy/int\n  - ops/policy/pub\n".to_owned(),
            ),
            (
                "docs/domain/ops/policy/loc.md",
                snippet("policy", "Loc", "Local ops.", "visibility: local\n", &[], "Ops local.\n"),
            ),
            (
                "docs/domain/ops/policy/int.md",
                snippet("policy", "Int", "Internal ops.", "visibility: internal\n", &[], "Ops internal.\n"),
            ),
            (
                "docs/domain/ops/policy/pub.md",
                snippet("policy", "Pub", "Public ops.", "visibility: public\n", &[], "Ops public.\n"),
            ),
            (
                "docs/domain/ops/procedure/run-loc.md",
                snippet(
                    "procedure",
                    "RunLoc",
                    "Local ops run.",
                    "visibility: local\n",
                    &["- ops/policy/int"],
                    "Run local ops.\n",
                ),
            ),
        ],
    );
    sync(&env, &platform);

    let company_repo = |name: &str, files: &[(&str, String)]| {
        let slug = format!("company-{name}");
        let repo = env.git_repo(&slug);
        repo.write(
            "instrukt.yaml",
            &format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: {slug}\ncompany_repository: true\ncompany_name: {name}\n"
            ),
        )
        .write(
            "company.yaml",
            &format!("schema_version: 8\ncompany: {name}\n"),
        );
        for (path, body) in files {
            repo.write(path, body);
        }
        repo.commit("company docs");
        repo
    };

    let acme = company_repo(
        "acme",
        &[
            (
                "docs/project/concept/loc.md",
                snippet(
                    "concept",
                    "AcmeLoc",
                    "Acme local.",
                    "visibility: local\n",
                    &["- project/company-acme/concept/int"],
                    "Acme local body.\n",
                ),
            ),
            (
                "docs/project/concept/int.md",
                snippet(
                    "concept",
                    "AcmeInt",
                    "Acme internal.",
                    "visibility: internal\n",
                    &["- project/company-acme/concept/pub"],
                    "Acme internal body.\n",
                ),
            ),
            (
                "docs/project/concept/pub.md",
                snippet(
                    "concept",
                    "AcmePub",
                    "Acme public.",
                    "visibility: public\n",
                    &[],
                    "Acme public body.\n",
                ),
            ),
        ],
    );
    sync(&env, &acme);

    let beta = company_repo(
        "beta",
        &[
            (
                "docs/project/concept/loc.md",
                snippet(
                    "concept",
                    "BetaLoc",
                    "Beta local.",
                    "visibility: local\n",
                    &[],
                    "Beta local body.\n",
                ),
            ),
            (
                "docs/project/concept/int.md",
                snippet(
                    "concept",
                    "BetaInt",
                    "Beta internal.",
                    "visibility: internal\n",
                    &[],
                    "Beta internal body.\n",
                ),
            ),
            (
                "docs/project/concept/pub.md",
                snippet(
                    "concept",
                    "BetaPub",
                    "Beta public.",
                    "visibility: public\n",
                    &[],
                    "Beta public body.\n",
                ),
            ),
        ],
    );
    sync(&env, &beta);

    let gamma = company_repo(
        "gamma",
        &[(
            "docs/project/concept/int.md",
            snippet(
                "concept",
                "GammaInt",
                "Gamma internal.",
                "visibility: internal\n",
                &[],
                "Gamma internal body.\n",
            ),
        )],
    );
    sync(&env, &gamma);

    // 1. Unrestricted caller (Full): sees local, internal, and public across
    //    the global domain and both companies.
    let full_ops_index = env
        .run(env.home(), ["docs", "index", "--domain", "ops"])
        .success();
    let full_beta_index = env
        .run(env.home(), ["docs", "index", "--project", "company-beta"])
        .success();
    let full_get_all = env
        .run(
            env.home(),
            [
                "docs",
                "get",
                "ops/policy/loc",
                "project/company-acme/concept/loc",
                "project/company-beta/concept/loc",
                "project/company-beta/concept/int",
                "project/company-beta/concept/pub",
            ],
        )
        .success();

    // 2. Record a company-bound conversation session (`company: acme`) in state/instrukt.db.
    {
        let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
        let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
                "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,session,role) VALUES ('acme','slack','C1','conv-acme','t3:acme-conv','company-agent')",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }
    env.set_env("T3CODE_THREAD_ID", "acme-conv");

    let acme_own_index = env.run(acme.path(), ["docs", "index"]).success();
    let acme_ops_domain = env
        .run(acme.path(), ["docs", "get", "--domain", "ops"])
        .success();
    let acme_own_closure = env
        .run(
            acme.path(),
            [
                "docs",
                "get",
                "--closure",
                "project/company-acme/concept/loc",
            ],
        )
        .success();
    let acme_ops_closure = env
        .run(
            acme.path(),
            ["docs", "get", "--closure", "ops/procedure/run-loc"],
        )
        .success();
    let acme_beta_index = env
        .run(acme.path(), ["docs", "index", "--project", "company-beta"])
        .success();
    let acme_beta_pub = env
        .run(
            acme.path(),
            ["docs", "get", "project/company-beta/concept/pub"],
        )
        .success();
    let acme_beta_loc = env
        .run(
            acme.path(),
            ["docs", "get", "project/company-beta/concept/loc"],
        )
        .failure();
    let acme_beta_int = env
        .run(
            acme.path(),
            ["docs", "get", "project/company-beta/concept/int"],
        )
        .failure();
    let acme_gamma_index = env
        .run(acme.path(), ["docs", "index", "--project", "company-gamma"])
        .success();

    insta::assert_snapshot!(
        "visibility-gating-by-caller-relationship",
        format!(
            "=== FULL_OPS_INDEX ===\n{}\n=== FULL_BETA_INDEX ===\n{}\n=== FULL_GET_ALL ===\n{}\n=== ACME_OWN_INDEX ===\n{}\n=== ACME_OPS_DOMAIN ===\n{}\n=== ACME_OWN_CLOSURE ===\n{}\n=== ACME_OPS_CLOSURE ===\n{}\n=== ACME_BETA_INDEX ===\n{}\n=== ACME_BETA_PUB ===\n{}\n=== ACME_BETA_LOC_ERR ===\n{}\n=== ACME_BETA_INT_ERR ===\n{}\n=== ACME_GAMMA_INDEX ===\n{}",
            common::mask_published_commits(&env.normalized_stdout(&full_ops_index)),
            common::mask_published_commits(&env.normalized_stdout(&full_beta_index)),
            common::mask_published_commits(&env.normalized_stdout(&full_get_all)),
            common::mask_published_commits(&env.normalized_stdout(&acme_own_index)),
            common::mask_published_commits(&env.normalized_stdout(&acme_ops_domain)),
            common::mask_published_commits(&env.normalized_stdout(&acme_own_closure)),
            common::mask_published_commits(&env.normalized_stdout(&acme_ops_closure)),
            common::mask_published_commits(&env.normalized_stdout(&acme_beta_index)),
            common::mask_published_commits(&env.normalized_stdout(&acme_beta_pub)),
            common::mask_published_commits(&env.normalized_stderr(&acme_beta_loc)),
            common::mask_published_commits(&env.normalized_stderr(&acme_beta_int)),
            common::mask_published_commits(&env.normalized_stdout(&acme_gamma_index)),
        )
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR16
#[test]
fn docs_index_surfaces_advisory_schedules_and_subscriptions_without_mutating_company_config() {
    let env = TestEnv::new();
    machine(&env);

    let erp = env.git_repo("erpnext-ops");
    erp.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: erpnext-ops\nmodules: {{todos: false}}\n"
        ),
    )
    .write(
        "docs/domain/erpnext/index.yaml",
        "description: ERPNext routines.\nskill: false\n",
    )
    .write(
        "docs/domain/erpnext/procedure/weekly-digest.md",
        &snippet(
            "procedure",
            "WeeklyDigest",
            "Weekly overdue digest.",
            "default_schedule: '0 9 * * 1'\ndefault_catch_up: once\n",
            &[],
            "Summarize overdue invoices.\n",
        ),
    )
    .write(
        "docs/domain/erpnext/procedure/invoice-alert.md",
        &snippet(
            "procedure",
            "InvoiceAlert",
            "Alert on overdue invoices.",
            "default_subscriptions:\n  - erpnext.invoice.*\n  - erpnext.payment.received\n",
            &[],
            "Handle invoice event.\n",
        ),
    )
    .write(
        "docs/domain/erpnext/procedure/hybrid-reconcile.md",
        &snippet(
            "procedure",
            "HybridReconcile",
            "Reconcile orders reactively and daily.",
            "default_schedule: '0 8 * * 1-5'\ndefault_catch_up: skip\ndefault_subscriptions:\n  - erpnext.sales_order.*\n",
            &[],
            "Reconcile orders.\n",
        ),
    )
    .write(
        "docs/domain/erpnext/procedure/plain-sop.md",
        &snippet(
            "procedure",
            "PlainSop",
            "Manual ERP check.",
            "",
            &[],
            "Run manually.\n",
        ),
    )
    .write(
        "docs/domain/erpnext/procedure/pending-routine.md",
        &snippet(
            "procedure",
            "PendingRoutine",
            "Future routine.",
            "delivered_by: [future-erp-routine]\ndefault_subscriptions:\n  - erpnext.future.*\n",
            &[],
            "Pending.\n",
        ),
    );
    erp.commit("seed erpnext routines");
    sync(&env, &erp);

    let company_yaml_before = format!(
        "schema_version: {}\ncompany: acme\n",
        instrukt_core::config::COMPANY_SCHEMA_VERSION
    );
    let acme = env.git_repo("company-acme");
    acme.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n"
        ),
    )
    .write("company.yaml", &company_yaml_before)
    .write("docs/project/index.yaml", "listed: []\n")
    .write(
        "docs/project/procedure/custom-hook.md",
        &snippet(
            "procedure",
            "CustomHook",
            "Acme custom webhook handler.",
            "visibility: local\ndefault_subscriptions:\n  - erpnext.lead.created\n",
            &[],
            "Handle lead.\n",
        ),
    );
    acme.commit("seed company acme");
    sync(&env, &acme);

    let domain_out = env.normalized_stdout(
        &env.run(
            acme.path(),
            [
                "docs",
                "index",
                "--areas",
                "procedure",
                "--domain",
                "erpnext",
            ],
        )
        .success(),
    );
    assert!(
        domain_out.contains(
            "erpnext/procedure/weekly-digest: Weekly overdue digest. (default schedule: 0 9 * * 1, catch_up: once)"
        ),
        "{domain_out}"
    );
    assert!(
        domain_out.contains(
            "erpnext/procedure/invoice-alert: Alert on overdue invoices. (default subscriptions: erpnext.invoice.*, erpnext.payment.received)"
        ),
        "{domain_out}"
    );
    assert!(
        domain_out.contains(
            "erpnext/procedure/hybrid-reconcile: Reconcile orders reactively and daily. (default schedule: 0 8 * * 1-5, catch_up: skip) (default subscriptions: erpnext.sales_order.*)"
        ),
        "{domain_out}"
    );
    assert!(
        domain_out.contains("erpnext/procedure/plain-sop: Manual ERP check.\n"),
        "{domain_out}"
    );
    assert!(
        domain_out.contains(
            "erpnext/procedure/pending-routine: Future routine. (delivered by: future-erp-routine)"
        ) && !domain_out.contains("erpnext.future.*"),
        "pending procedures must not advertise advisory defaults before delivery: {domain_out}"
    );

    let project_out = env.normalized_stdout(
        &env.run(
            acme.path(),
            [
                "docs",
                "index",
                "--areas",
                "procedure",
                "--project",
                "company-acme",
            ],
        )
        .success(),
    );
    assert!(
        project_out.contains(
            "project/company-acme/procedure/custom-hook: Acme custom webhook handler. (default subscriptions: erpnext.lead.created)"
        ),
        "{project_out}"
    );

    // Publication and index discovery never mutate company.yaml.
    assert_eq!(acme.read("company.yaml"), company_yaml_before);
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR17
#[test]
fn jailed_command_proxy_retrieves_only_public_docs_and_suppresses_local_paths() {
    use instrukt_core::config::{Env, JailedProviderCandidate, JailedRuntimeConfig};
    use instrukt_core::docs::{JailDocsOp, JailSpec, JailTool};
    use instrukt_core::home::Home;
    use instrukt_core::ids::{ProjectSlug, SnippetId};
    use instrukt_runner::jailed::{
        CompanyMcpToolExecutor, HelpdeskStore, NullActivitySink, ProxyCallRequest, ProxyContext,
        dispatch_tool_call, helpdesk_store,
    };
    use std::sync::Arc;

    let env = TestEnv::new();
    machine(&env);

    // Publish a global domain with local, internal, and public snippets.
    let domain_repo = env.git_repo("helpdesk-domain");
    domain_repo
        .write(
            "instrukt.yaml",
            &format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: helpdesk-domain\nmodules: {{todos: false}}\n"
            ),
        )
        .write(
            "docs/domain/help/index.yaml",
            "description: Help domain.\nskill: false\n",
        )
        .write(
            "docs/domain/help/concept/pub.md",
            &snippet(
                "concept",
                "PublicHelp",
                "Public help guidance.",
                "visibility: public\n",
                &[],
                "Support hours are 9-5.\n",
            ),
        )
        .write(
            "docs/domain/help/concept/int.md",
            &snippet(
                "concept",
                "InternalHelp",
                "Internal escalation playbook.",
                "visibility: internal\n",
                &[],
                "Internal pager secret.\n",
            ),
        )
        .write(
            "docs/domain/help/concept/loc.md",
            &snippet(
                "concept",
                "LocalHelp",
                "Local operator note.",
                "visibility: local\n",
                &[],
                "Local machine secret.\n",
            ),
        );
    domain_repo.commit("seed help domain");
    sync(&env, &domain_repo);

    // Publish company-acme with local, internal, and public snippets.
    let company_slug = ProjectSlug::parse("acme").unwrap();
    let acme = env.git_repo("company-acme");
    let company_dir = acme.path().to_path_buf();
    acme.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n"
        ),
    )
    .write(
        "company.yaml",
        &format!(
            "schema_version: {}\ncompany: acme\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .write("docs/project/index.yaml", "listed: []\n")
    .write(
        "docs/project/concept/public-faq.md",
        &snippet(
            "concept",
            "PublicFaq",
            "Public company FAQ.",
            "visibility: public\n",
            &[],
            "Acme ships worldwide.\n",
        ),
    )
    .write(
        "docs/project/concept/internal-pricing.md",
        &snippet(
            "concept",
            "InternalPricing",
            "Internal margin table.",
            "visibility: internal\n",
            &[],
            "Confidential 70% margin.\n",
        ),
    )
    .write(
        "docs/project/concept/local-creds.md",
        &snippet(
            "concept",
            "LocalCreds",
            "Local workstation notes.",
            "visibility: local\n",
            &[],
            "Private local token note.\n",
        ),
    );
    acme.commit("seed acme company docs");
    sync(&env, &acme);

    let home = Home::at_user_home(env.home().to_path_buf());
    let runtime_env = Env::from_pairs(Vec::<(String, String)>::new());
    let proc_id = SnippetId::parse("project/company-acme/procedure/help").unwrap();
    let jail = JailSpec {
        tools: vec![
            JailTool::Docs(JailDocsOp::Index),
            JailTool::Docs(JailDocsOp::Get),
        ],
    };
    let runtime_config = JailedRuntimeConfig {
        candidates: vec![JailedProviderCandidate {
            provider: "openrouter".into(),
            model: "google/gemini-2.5-flash".into(),
            api_key: "${KEY}".into(),
            base_url: None,
        }],
        cli_tools: Default::default(),
        image: instrukt_core::config::DEFAULT_JAILED_IMAGE.into(),
    };
    let mcp_exec: Arc<dyn instrukt_runner::jailed::McpToolExecutor> =
        Arc::new(CompanyMcpToolExecutor);
    let sink = NullActivitySink;
    let clock = || jiff::Timestamp::from_second(1_760_000_000).unwrap();

    let helpdesk = HelpdeskStore::new(&home);
    // Seed parent conversation/turn rows in state/helpdesk.db so pre-execution audit rows succeed.
    {
        let mut db = instrukt_core::state_db::StoreDb::open(&helpdesk_store(&home)).unwrap();
        db.write(|tx| -> Result<(), instrukt_core::state_db::StoreError> {
            tx.execute(
                "INSERT INTO helpdesk_conversations (id, company, procedure_id, principal_kind, principal_id, status, created_at, updated_at)
                 VALUES ('conv_dr17', 'acme', 'project/company-acme/procedure/help', 'visitor', 'v1', 'active', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO helpdesk_turns (id, conversation_id, ordinal, request_id, input_text, status, created_at)
                 VALUES ('turn_dr17', 'conv_dr17', 1, 'req_1', 'hello', 'running', '2026-01-01T00:00:00Z')",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }

    let handover_slot = std::sync::Mutex::new(None);
    let draft_slot = std::sync::Mutex::new(None);
    let review_verdict_slot = std::sync::Mutex::new(None);
    let ctx = ProxyContext {
        home: &home,
        env: &runtime_env,
        helpdesk: &helpdesk,
        company: &company_slug,
        company_dir: &company_dir,
        procedure_id: &proc_id,
        jail: &jail,
        runtime_config: &runtime_config,
        conversation_id: "conv_dr17",
        turn_id: "turn_dr17",
        attempt: 1,
        provider: "openrouter",
        model: "google/gemini-2.5-flash",
        verified_email: None,
        verified_customer: None,
        handover_slot: &handover_slot,
        draft_slot: &draft_slot,
        review_verdict_slot: &review_verdict_slot,
        mcp_executor: &mcp_exec,
        meter: None,
        activity: &sink,
        clock: &clock,
    };

    // 1. Listing via proxy shows strictly `public` snippets across company + global, with zero local checkout paths.
    let index_resp = dispatch_tool_call(
        &ctx,
        1,
        &ProxyCallRequest {
            kind: "docs".into(),
            target: "index".into(),
            arguments: serde_json::json!({}),
        },
    );
    assert!(index_resp.ok, "{}", index_resp.output);
    assert!(
        index_resp.output.contains("help/concept/pub"),
        "{}",
        index_resp.output
    );
    assert!(
        index_resp
            .output
            .contains("project/company-acme/concept/public-faq"),
        "{}",
        index_resp.output
    );
    for forbidden in [
        "help/concept/int",
        "help/concept/loc",
        "project/company-acme/concept/internal-pricing",
        "project/company-acme/concept/local-creds",
        "# Source of ",
        &domain_repo.path().display().to_string(),
        &company_dir.display().to_string(),
    ] {
        assert!(
            !index_resp.output.contains(forbidden),
            "jailed docs index leaked `{forbidden}`:\n{}",
            index_resp.output
        );
    }

    // 2. Direct `docs get` on public snippets succeeds and suppresses local checkout paths.
    let get_pub = dispatch_tool_call(
        &ctx,
        2,
        &ProxyCallRequest {
            kind: "docs".into(),
            target: "get".into(),
            arguments: serde_json::json!({
                "ids": ["help/concept/pub", "project/company-acme/concept/public-faq"]
            }),
        },
    );
    assert!(get_pub.ok, "{}", get_pub.output);
    assert!(
        get_pub.output.contains("Support hours are 9-5."),
        "{}",
        get_pub.output
    );
    assert!(
        get_pub.output.contains("Acme ships worldwide."),
        "{}",
        get_pub.output
    );
    assert!(
        !get_pub
            .output
            .contains(&domain_repo.path().display().to_string())
            && !get_pub.output.contains(&company_dir.display().to_string()),
        "jailed docs get leaked checkout path:\n{}",
        get_pub.output
    );

    // 3. Requesting any `local` or `internal` snippet directly (including own company's!) fails as unknown ID.
    for hidden_id in [
        "help/concept/int",
        "help/concept/loc",
        "project/company-acme/concept/internal-pricing",
        "project/company-acme/concept/local-creds",
    ] {
        let hidden = dispatch_tool_call(
            &ctx,
            3,
            &ProxyCallRequest {
                kind: "docs".into(),
                target: "get".into(),
                arguments: serde_json::json!({ "ids": [hidden_id] }),
            },
        );
        assert!(!hidden.ok, "hidden snippet `{hidden_id}` must fail");
        assert!(
            hidden.output.to_lowercase().contains("unknown"),
            "expected unknown-id error for `{hidden_id}`, got: {}",
            hidden.output
        );
        assert!(
            !hidden.output.contains("Confidential") && !hidden.output.contains("secret"),
            "must not disclose hidden body: {}",
            hidden.output
        );
    }
}
