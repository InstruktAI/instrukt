//! `instrukt docs index|get`
//! (`docs/project/spec/feature/docs/progressive-retrieval.md`).
//!
//! Every home is published by the real `instrukt sync` from temporary
//! project repositories (`support/documented.rs`).

#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::common;
use crate::fixtures::documented;
use assert_cmd::assert::Assert;
use common::{Repo, TestEnv};
use documented::{project, snippet, sync};
use sha2::{Digest, Sha256};

/// Command output with the test's temporary directory shown as `[TMP]`.
fn text(env: &TestEnv, bytes: &[u8]) -> String {
    let base = env.home().parent().unwrap().display().to_string();
    common::mask_published_commits(&String::from_utf8_lossy(bytes).replace(&base, "[TMP]"))
}

fn stdout(env: &TestEnv, assert: &Assert) -> String {
    text(env, &assert.get_output().stdout)
}

fn stderr(env: &TestEnv, assert: &Assert) -> String {
    text(env, &assert.get_output().stderr)
}

const CARE: &str = "- acme/principle/care";
const RULES: &str = "- acme/policy/rules";
const TERMS: &str = "- acme/concept/terms";
const GENERAL: &str = "- general";

/// Project `platform`, committed and published: it owns `general`, whose
/// index expands one spec that `acme`'s procedures read by domain name.
fn publish_general(env: &TestEnv) {
    let platform = project(
        env,
        "platform",
        &[
            (
                "docs/general/spec/ground.md",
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
                "docs/general/index.yaml",
                "compression: off\nexpanded: [general/spec/ground]\n".to_owned(),
            ),
        ],
    );
    sync(env, &platform);
}

/// Project `demo` with `files` committed, on a computer where `general` is
/// published.
fn demo_project(env: &TestEnv, files: &[(&str, String)]) -> Repo {
    publish_general(env);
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
                &[RULES, GENERAL],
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
                &[RULES, TERMS, GENERAL],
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
    insta::assert_snapshot!("filtered-index", stdout(&env, &listed));

    let read = env
        .run(demo.path(), ["docs", "get", "acme/procedure/work"])
        .success();
    insta::assert_snapshot!("procedure-with-reads-not-loaded", stdout(&env, &read));

    // A required read that was asked for is loaded, not listed; the
    // stripped section shows the read pipeline.
    let both = env
        .run(
            demo.path(),
            ["docs", "get", "acme/policy/rules", "acme/principle/care"],
        )
        .success();
    insta::assert_snapshot!("policy-with-its-read", stdout(&env, &both));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR1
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
    insta::assert_snapshot!("default-index-in-a-project", stdout(&env, &in_demo));

    let outside = env.path("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let published_only = env.run(&outside, ["docs", "index"]).success();
    insta::assert_snapshot!(
        "default-index-outside-projects",
        stdout(&env, &published_only)
    );

    let others = env
        .run(&outside, ["docs", "index", "--project", "other"])
        .success();
    insta::assert_snapshot!("other-project-index", stdout(&env, &others));

    let read = env
        .run(&outside, ["docs", "get", "project/other/concept/notes"])
        .success();
    insta::assert_snapshot!("other-project-local-read", stdout(&env, &read));

    let local = env
        .run(demo.path(), ["docs", "get", "project/demo/spec/feature/x"])
        .success();
    insta::assert_snapshot!("own-local-read", stdout(&env, &local));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR1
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
    let listed = stdout(&env, &listed)
        .replace(&main, "[MAIN]")
        .replace(&published, "[PUBLISHED]");
    insta::assert_snapshot!("index-behind-main", listed);

    let read = env
        .run(demo.path(), ["docs", "get", "beta/spec/thing"])
        .success();
    let read = stdout(&env, &read)
        .replace(&main, "[MAIN]")
        .replace(&published, "[PUBLISHED]");
    insta::assert_snapshot!("get-behind-main", read);
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR1
#[test]
fn an_agent_asking_for_what_is_not_there_is_told_so() {
    let env = TestEnv::new();
    let cwd = env.path("");

    let nothing = env.run(&cwd, ["docs", "index"]).success();
    insta::assert_snapshot!("nothing-published-index", stdout(&env, &nothing));
    let unpublished = env
        .run(&cwd, ["docs", "get", "acme/policy/rules"])
        .failure();
    insta::assert_snapshot!("nothing-published-get", stderr(&env, &unpublished));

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
    insta::assert_snapshot!("unknown-id", stderr(&env, &unknown));

    let domain = env
        .run(
            demo.path(),
            ["docs", "index", "--domain", "acme", "--domain", "delta"],
        )
        .failure();
    insta::assert_snapshot!("unknown-domain", stderr(&env, &domain));

    let nobody = env
        .run(demo.path(), ["docs", "index", "--project", "nobody"])
        .success();
    insta::assert_snapshot!("unknown-project", stdout(&env, &nobody));

    std::fs::remove_file(env.instrukt_home().join("docs/project/demo/design/y.md")).unwrap();
    let missing = env
        .run(demo.path(), ["docs", "get", "project/demo/design/y"])
        .failure();
    insta::assert_snapshot!("missing-local-file", stderr(&env, &missing));
}

/// Procedures with root frontmatter whose closures must refuse: one
/// requires a pending snippet, one of the project requires what another
/// project stops publishing ([`ABSENT`]); and an overview requiring a
/// pending snippet, whose closure leaves it out.
fn refused_files() -> Vec<(&'static str, String)> {
    vec![
        (
            "docs/domain/acme/procedure/blocked.md",
            snippet(
                "procedure",
                "Blocked",
                "Cannot start yet.",
                "role: blocked\n",
                &["- acme/spec/coming"],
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
            "docs/domain/acme/design/overview.md",
            snippet(
                "design",
                "Overview",
                "How acme fits together.",
                "",
                &["- acme/spec/coming", RULES],
                "Overview.\n",
            ),
        ),
    ]
}

/// The home file of a snippet another project publishes when `demo`
/// syncs, and no longer publishes when `demo`'s closures are read.
const ABSENT: &str = "docs/elsewhere/spec/absent.md";

/// Project `demo` with the procedures closures read and refuse, published.
fn published_closures(env: &TestEnv) -> Repo {
    let mut files = demo_files();
    files.extend(refused_files());
    files.push((
        "instrukt.yaml",
        format!(
            "schema_version: {}\nproject: demo\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    ));
    let absent = env.instrukt_home().join(ABSENT);
    std::fs::create_dir_all(absent.parent().unwrap()).unwrap();
    std::fs::write(&absent, "published elsewhere\n").unwrap();
    let demo = demo_project(env, &files);
    sync(env, &demo);
    std::fs::remove_file(&absent).unwrap();
    demo
}

/// The refusal of the closure of `id`: nothing on stdout, the reason on
/// stderr.
fn refused_closure(env: &TestEnv, demo: &Repo, id: &str) -> String {
    let refused = env
        .run(demo.path(), ["docs", "get", "--closure", id])
        .failure();
    assert!(refused.get_output().stdout.is_empty(), "{id}");
    stderr(env, &refused)
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR2
#[test]
fn an_agent_starts_a_procedure_with_everything_it_requires_in_one_read() {
    let env = TestEnv::new();
    let demo = published_closures(&env);

    // `start` requires `rules`, `terms` and domain `general`; both snippets
    // require `care`, which the closure holds once, and `general` brings
    // its expanded `ground`.
    let closure = env
        .run(
            demo.path(),
            ["docs", "get", "--closure", "acme/procedure/start"],
        )
        .success();
    insta::assert_snapshot!("closure", stdout(&env, &closure));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR2
#[test]
fn a_closure_whose_required_read_is_pending_is_refused_naming_it() {
    let env = TestEnv::new();
    let demo = published_closures(&env);
    insta::assert_snapshot!(
        "closure-refused-pending",
        refused_closure(&env, &demo, "acme/procedure/blocked")
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR2
#[test]
fn a_closure_whose_required_read_cannot_be_read_is_refused_naming_it() {
    let env = TestEnv::new();
    let demo = published_closures(&env);
    insta::assert_snapshot!(
        "closure-refused-unreadable",
        refused_closure(&env, &demo, "project/demo/procedure/broken")
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR2
#[test]
fn a_closure_is_read_for_exactly_one_snippet() {
    let env = TestEnv::new();
    let demo = published_closures(&env);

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
    insta::assert_snapshot!("closure-of-two-ids", stderr(&env, &two));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR2
#[test]
fn a_closure_of_any_snippet_leaves_out_and_names_what_cannot_be_read() {
    let env = TestEnv::new();
    let demo = published_closures(&env);

    let overview = env
        .run(
            demo.path(),
            ["docs", "get", "--closure", "acme/design/overview"],
        )
        .success();
    insta::assert_snapshot!("closure-of-an-overview", stdout(&env, &overview));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR4
#[test]
fn an_agent_reads_a_domain_with_what_it_shows_in_full_and_what_it_lists() {
    let env = TestEnv::new();
    let demo = published_demo(&env);

    // `acme` expands `work`, which requires `rules` (requiring `care`) and
    // domain `general`; it lists `terms` and has the triggered `greet`.
    let read = env
        .run(demo.path(), ["docs", "get", "--domain", "acme"])
        .success();
    insta::assert_snapshot!("domain-read", stdout(&env, &read));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR4
#[test]
fn an_agent_reading_a_domain_without_an_index_is_told_how_to_list_it() {
    let env = TestEnv::new();
    let demo = published_demo(&env);

    let read = env
        .run(demo.path(), ["docs", "get", "--domain", "gamma"])
        .success();
    insta::assert_snapshot!("domain-without-index", stdout(&env, &read));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR4
#[test]
fn an_agent_reading_a_reserved_name_as_a_domain_is_told_the_valid_ones() {
    let env = TestEnv::new();
    let demo = published_demo(&env);

    let reserved = env
        .run(demo.path(), ["docs", "get", "--domain", "project"])
        .failure();
    insta::assert_snapshot!("domain-reserved", stderr(&env, &reserved));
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
    insta::assert_snapshot!("domain-sources", stdout(&env, &listed));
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
    insta::assert_snapshot!("snippet-source", stdout(&env, &read));
}

const RUNTIMES: &str = "schema_version: 13\nrunner: {runtime: t3}\n";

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
    let demo = project(
        &env,
        "demo",
        &[("docs/domain/acme/procedure/report.md", procedure.clone())],
    );
    sync(&env, &demo);

    env.set_env("T3CODE_THREAD_ID", "session-one");
    let first = env
        .run(demo.path(), ["docs", "get", "acme/procedure/report"])
        .success();
    insta::assert_snapshot!("first-session", stdout(&env, &first));
    env.set_env("T3CODE_THREAD_ID", "session-two");
    let second = env
        .run(demo.path(), ["docs", "get", "acme/procedure/report"])
        .success();
    insta::assert_snapshot!("second-session", stdout(&env, &second));

    let published =
        std::fs::read_to_string(env.instrukt_home().join("docs/acme/procedure/report.md")).unwrap();
    assert_eq!(
        published, procedure,
        "the published procedure keeps the request"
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
            stdout(&env, &first),
            stdout(&env, &second),
            stdout(&env, &direct)
        )
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR3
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
        &format!(
            "schema_version: {}\nproject: demo\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    demo.commit("chore: project configuration");
    sync(&env, &demo);
    let other = project(&env, "other", &[]);
    other.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: other\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );

    let in_demo = env
        .run(demo.path(), ["docs", "get", "acme/procedure/verify"])
        .success();
    insta::assert_snapshot!("value-of-demo", stdout(&env, &in_demo));
    let in_other = env
        .run(other.path(), ["docs", "get", "acme/procedure/verify"])
        .success();
    insta::assert_snapshot!("value-of-other", stdout(&env, &in_other));

    // Outside every project the global layer alone answers, and it has no
    // project identity.
    let outside = env.path("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let refused = env
        .run(&outside, ["docs", "get", "acme/procedure/verify"])
        .failure();
    insta::assert_snapshot!("value-outside-projects", stdout(&env, &refused));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR3
#[test]
fn a_value_that_cannot_be_resolved_is_named_with_why_and_the_read_fails() {
    let env = TestEnv::new();
    machine(&env);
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
        &[("docs/domain/acme/procedure/fragile.md", fragile)],
    );
    sync(&env, &demo);

    let failed = env
        .run(demo.path(), ["docs", "get", "acme/procedure/fragile"])
        .failure();
    insta::assert_snapshot!("unresolved-values", stdout(&env, &failed));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR3
#[test]
fn a_snippet_that_runs_a_command_is_refused_at_publication_and_runs_nothing_when_read() {
    let env = TestEnv::new();
    machine(&env);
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
    let demo = project(
        &env,
        "demo",
        &[("docs/domain/acme/procedure/runs.md", runs("Runs"))],
    );
    let refused = env.run(demo.path(), ["sync"]).failure();
    insta::assert_snapshot!(
        "command-refused-at-publication",
        format!("{}{}", stdout(&env, &refused), stderr(&env, &refused))
            .replace(&demo.head(), "[SHA]")
    );
    assert!(!env.instrukt_home().join("docs/acme").exists());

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
    insta::assert_snapshot!("leftover-command-inert", stdout(&env, &read));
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
fn a_snippet_read_shows_linked_references_as_plain_ids() {
    let env = TestEnv::new();
    let demo = published_linked_demo(&env);
    let read = env
        .run(demo.path(), ["docs", "get", "acme/policy/rules"])
        .success();
    insta::assert_snapshot!("linked-snippet", stdout(&env, &read));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR9
#[test]
fn a_closure_follows_linked_ids_once() {
    let env = TestEnv::new();
    let demo = published_linked_demo(&env);
    let read = env
        .run(
            demo.path(),
            ["docs", "get", "acme/procedure/start", "--closure"],
        )
        .success();
    insta::assert_snapshot!("linked-closure", stdout(&env, &read));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR9
#[test]
fn a_domain_read_shows_reference_links_as_ids() {
    let env = TestEnv::new();
    let demo = published_linked_demo(&env);
    let read = env
        .run(demo.path(), ["docs", "get", "--domain", "acme"])
        .success();
    insta::assert_snapshot!("linked-domain", stdout(&env, &read));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR9
#[test]
fn rendered_agent_instructions_show_reference_links_as_ids() {
    let mut env = TestEnv::new();
    // The hook sections call the built `instrukt` by name.
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_instrukt"))
        .parent()
        .unwrap();
    let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
    env.set_env("PATH", &path);
    let demo = published_linked_demo(&env);
    env.run(demo.path(), ["hooks", "install"]).success();
    demo.commit("instructions");
    env.finished_hook_run(demo.path(), instrukt_core::repository::Hook::PostCommit);
    let agents = demo.git(["show", "HEAD:AGENTS.md"]);
    insta::assert_snapshot!("linked-root-agents", text(&env, agents.as_bytes()));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR1
// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR8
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
    insta::assert_snapshot!("project-store-with-source", stdout(&env, &removed));
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR13
#[test]
fn an_agent_reads_supported_snippets_after_the_curated_collection_is_retired() {
    let env = TestEnv::new();
    let demo = published_demo(&env);
    let index_path = env.instrukt_home().join("state/index.yaml");
    let mut legacy: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&index_path).unwrap()).unwrap();
    legacy["schema_version"] = 3.into();
    legacy["third_party"] = serde_yaml_ng::from_str(
        "- id: third-party/tool/guide\n  description: Tool.\n  path: third-party/tool/guide.md\n  source_project: demo\n",
    ).unwrap();
    std::fs::write(&index_path, serde_yaml_ng::to_string(&legacy).unwrap()).unwrap();
    let generated = env.instrukt_home().join("docs/third-party/tool");
    std::fs::create_dir_all(&generated).unwrap();
    std::fs::write(generated.join("guide.md"), "# Tool\n").unwrap();
    sync(&env, &demo);

    let listing = env.run(demo.path(), ["docs", "index"]).success();
    let reading = env
        .run(demo.path(), ["docs", "get", "acme/policy/rules"])
        .success();
    let former = env
        .run(demo.path(), ["docs", "get", "third-party/tool/guide"])
        .failure();
    let selector = env
        .run(demo.path(), ["docs", "index", "--third-party"])
        .failure();
    insta::assert_snapshot!(
        "retired-collection",
        format!(
            "{}\n{}\n{}\n{}",
            stdout(&env, &listing),
            stdout(&env, &reading),
            stderr(&env, &former),
            stderr(&env, &selector)
        )
    );
}

// spec: project/instrukt/spec/feature/docs/progressive-retrieval UC-DR14
#[test]
fn closure_renders_compressed_units_and_omits_ambient_general_while_direct_reads_stay_prose() {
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
        &["- general/principle/ground"],
        "Follow core.\n",
    );
    let extra = snippet(
        "policy",
        "Extra",
        "Non-ambient listed general policy.",
        "",
        &[],
        "Apply extra when needed.\n",
    );
    let audit = snippet(
        "procedure",
        "Audit",
        "Audit general doctrine.",
        "",
        &["- general/policy/core"],
        "Run the audit.\n",
    );
    let platform = project(
        &env,
        "platform",
        &[
            (
                "docs/general/index.yaml",
                "compression: baseline\nexpanded:\n  - general/policy/core\nlisted:\n  - general/policy/extra\n".to_owned(),
            ),
            ("docs/general/principle/ground.md", ground.clone()),
            ("docs/general/policy/core.md", core.clone()),
            ("docs/general/policy/extra.md", extra),
            ("docs/general/procedure/audit.md", audit),
            (
                "docs/_compressed/general/principle/ground.md",
                unit_for(&ground, "- MUST stand on ground\n"),
            ),
            (
                "docs/_compressed/general/policy/core.md",
                unit_for(&core, "- MUST follow core\n"),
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
            "- general",
            "- general/policy/extra",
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
    let general_closure = env
        .run(
            demo.path(),
            ["docs", "get", "--closure", "general/procedure/audit"],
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
            "PROJECT_CLOSURE\n{}\nGENERAL_CLOSURE\n{}\nDIRECT_READ\n{}\nDEGRADED_CLOSURE\n{}",
            stdout(&env, &project_closure),
            stdout(&env, &general_closure),
            stdout(&env, &direct_read),
            stdout(&env, &degraded_closure),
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
    let error = stderr(&env, &shown);
    assert!(
        error.contains("unknown snippet id: acme/procedure/unknown"),
        "{error}"
    );
    assert!(
        error.contains(id) && error.contains("missing field `description`"),
        "{error}"
    );
}
