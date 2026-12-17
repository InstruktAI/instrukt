//! `project/instrukt/spec/feature/publication/editor-schemas`: the binary
//! writes JSON Schemas of its own document types into the repository's
//! `.instrukt/schemas/`, and init and the pre-commit section keep a relative
//! modeline at the top of each file they describe.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use crate::common;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use common::{Repo, TestEnv};
use instrukt_core::docs::{DomainIndex, PositionSchema, ProjectIndex, SystemIndex};

/// The schema files instrukt generates.
const SCHEMAS: [&str; 5] = [
    "system-index.schema.json",
    "domain-index.schema.json",
    "project-index.schema.json",
    "snippet-schema.schema.json",
    "instrukt.schema.json",
];

/// `text` with each temporary file name (`.tmp` and six random characters)
/// shown as `.tmp[RANDOM]`.
fn without_temporary_names(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(".tmp") {
        out.push_str(&rest[..at]);
        out.push_str(".tmp[RANDOM]");
        let after = &rest[at + 4..];
        let random = after
            .char_indices()
            .take(6)
            .take_while(|(_, c)| c.is_ascii_alphanumeric())
            .map(|(i, c)| i + c.len_utf8())
            .last()
            .unwrap_or(0);
        rest = &after[random..];
    }
    out.push_str(rest);
    out
}

/// A repository holding a file of every kind an editor schema describes.
fn authored(env: &TestEnv, name: &str) -> Repo {
    let repo = env.git_repo(name);
    repo.write("docs/system/index.yaml", "expanded: []\n");
    repo.write(
        "docs/domain/sdlc/index.yaml",
        "description: How code is built.\n",
    );
    repo.write(
        "docs/domain/sdlc/schema.yaml",
        "spec/feature:\n  required: [Use cases]\n",
    );
    repo
}

/// Local validation needs a machine layer and the repository's remote identity.
fn validation_context(env: &TestEnv, repo: &Repo) {
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    repo.git([
        "remote",
        "add",
        "origin",
        "https://github.com/acme/demo.git",
    ]);
    repo.git(["config", "branch.main.remote", "origin"]);
}

/// The file a modeline in `file` (relative to `repo`) points at.
fn schema_of(repo: &Repo, file: &str) -> PathBuf {
    let text = repo.read(file);
    let first = text.lines().next().unwrap();
    let (_, target) = first.split_once("$schema=").unwrap();
    let dir = repo.path().join(file);
    dir.parent().unwrap().join(target)
}

/// The generated schemas below `repo`, by name.
fn schemas(repo: &Repo) -> Vec<(String, Vec<u8>)> {
    SCHEMAS
        .iter()
        .map(|name| {
            let path = repo.path().join(".instrukt/schemas").join(name);
            ((*name).to_owned(), std::fs::read(path).unwrap())
        })
        .collect()
}

const DESCRIBED: [&str; 5] = [
    "instrukt.yaml",
    "docs/system/index.yaml",
    "docs/domain/sdlc/index.yaml",
    "docs/domain/sdlc/schema.yaml",
    "docs/project/index.yaml",
];

// spec: project/instrukt/spec/feature/publication/editor-schemas UC-ES1
#[test]
fn each_file_names_its_generated_schema_by_a_path_inside_the_repository() {
    let initialize = |env: &TestEnv| {
        let repo = authored(env, "demo");
        validation_context(env, &repo);
        env.run(repo.path(), ["init"]).success();
        env.run(repo.path(), ["config", "validate"]).success();
        env.run(repo.path(), ["docs", "validate"]).success();
        repo
    };
    let env = TestEnv::new();
    let repo = initialize(&env);
    let other_env = TestEnv::new();
    let other = initialize(&other_env);

    // Embedding a home path changes the file when the same project is
    // initialized on another machine. Compare bytes before masking paths.
    for entry in walkdir::WalkDir::new(repo.path())
        .into_iter()
        .filter_entry(|entry| entry.file_name() != ".git")
    {
        let entry = entry.unwrap();
        if entry.file_type().is_file() {
            let path = entry.path().strip_prefix(repo.path()).unwrap();
            assert!(
                std::fs::read(entry.path()).unwrap()
                    == std::fs::read(other.path().join(path)).unwrap(),
                "{} differs between fixture homes",
                path.display()
            );
        }
    }

    let first_lines: Vec<String> = DESCRIBED
        .iter()
        .map(|file| format!("{file}: {}", repo.read(file).lines().next().unwrap()))
        .collect();
    insta::assert_snapshot!("modelines", first_lines.join("\n"));
    let root = repo.path().canonicalize().unwrap();
    for file in DESCRIBED {
        let schema = schema_of(&repo, file).canonicalize().unwrap();
        assert!(
            schema.starts_with(root.join(".instrukt/schemas")),
            "{file} names a schema inside the repository: {}",
            schema.display()
        );
    }
    // The owning types supply the grammar tested by the docs and config
    // validators. Check the actual editor targets, not just a schema directory.
    for (file, expected) in DESCRIBED.into_iter().zip([
        instrukt_core::config::editor_schema(),
        SystemIndex::editor_schema(),
        DomainIndex::editor_schema(),
        PositionSchema::editor_schema(),
        ProjectIndex::editor_schema(),
    ]) {
        let actual: serde_json::Value =
            serde_json::from_slice(&std::fs::read(schema_of(&repo, file)).unwrap()).unwrap();
        assert_eq!(actual, expected, "{file}");
    }
    let home = env.home().display().to_string();
    let portable = |text: String| text.replace(&home, "[EXPOSED FIXTURE HOME]");
    for (name, bytes) in schemas(&repo) {
        insta::assert_snapshot!(name, portable(String::from_utf8(bytes).unwrap()));
    }
    // A project index cannot declare the system index's agents key.
    let file = "docs/project/index.yaml";
    let schema: serde_json::Value =
        serde_json::from_slice(&std::fs::read(schema_of(&repo, file)).unwrap()).unwrap();
    assert_eq!(schema["additionalProperties"], false);
    assert!(schema["properties"].get("agents").is_none());
    repo.write(file, &format!("{}\nagents: {{}}\n", repo.read(file)));
    env.run(repo.path(), ["docs", "validate"]).failure();
}

#[test]
fn a_configuration_write_preserves_the_modeline() {
    let env = TestEnv::new();
    let repo = env.git_repo("demo");
    validation_context(&env, &repo);
    env.run(repo.path(), ["init"]).success();

    let out = env
        .run(repo.path(), ["config", "get", "--revision"])
        .success();
    let revision = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    env.run(
        repo.path(),
        [
            "config",
            "patch",
            "--revision",
            revision.trim(),
            "--yaml",
            "board: false",
        ],
    )
    .success();
    insta::assert_snapshot!("patched-layer", repo.read("instrukt.yaml"));
}

#[cfg(unix)]
#[test]
fn linked_schemas_are_replaced_and_a_linked_file_is_left_and_named() {
    let env = TestEnv::new();
    let elsewhere = env.path("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let repo = env.git_repo("demo");
    let schemas_dir = repo.path().join(".instrukt/schemas");
    std::fs::create_dir_all(repo.path().join(".instrukt")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &schemas_dir).unwrap();
    // A domain index that would take a modeline, a link to a file kept
    // elsewhere.
    let index_copy = env.path("ops-index.yaml");
    let index_text = "description: Operations\n";
    std::fs::write(&index_copy, index_text).unwrap();
    let linked_index = repo.path().join("docs/domain/ops/index.yaml");
    std::fs::create_dir_all(linked_index.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&index_copy, &linked_index).unwrap();
    let is_dir = |path: &std::path::Path| std::fs::symlink_metadata(path).unwrap().is_dir();

    let init = env.run(repo.path(), ["init"]).success();
    insta::assert_snapshot!("init-beside-linked-schemas", env.normalized_stdout(&init));
    assert!(
        is_dir(&schemas_dir),
        "the link is replaced by the directory"
    );
    assert_eq!(
        std::fs::read_dir(&elsewhere).unwrap().count(),
        0,
        "nothing was written through the link"
    );
    assert_eq!(std::fs::read_to_string(&index_copy).unwrap(), index_text);

    // The schemas linked again before a sync.
    std::fs::remove_dir_all(repo.path().join("docs/domain")).unwrap();
    let sha = repo.commit("adopt instrukt");
    std::fs::remove_dir_all(&schemas_dir).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &schemas_dir).unwrap();

    let synced = env.run(repo.path(), ["sync"]).success();
    insta::assert_snapshot!(
        "sync-beside-linked-schemas",
        env.normalized_stdout(&synced).replace(&sha, "[SHA]")
    );
    assert!(is_dir(&schemas_dir));
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
}

// spec: project/instrukt/spec/feature/publication/editor-schemas UC-ES2
#[test]
fn publication_brings_older_schemas_and_modelines_to_the_installed_instrukt() {
    // The hook sections call the built `instrukt` by name.
    let mut env = TestEnv::new();
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_instrukt"))
        .parent()
        .unwrap();
    let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
    env.set_env("PATH", &path);
    let current = authored(&env, "current");
    env.run(current.path(), ["init"]).success();
    let repo = authored(&env, "demo");
    env.run(repo.path(), ["init"]).success();
    repo.commit("adopt instrukt");
    // The commit's post-commit section started a detached sync; it ends
    // before anything below changes the schemas.
    env.finished_hook_run(repo.path(), instrukt_core::repository::Hook::PostCommit);
    env.run(repo.path(), ["sync"]).success();

    // What an older instrukt left: other schema content.
    repo.write(".instrukt/schemas/domain-index.schema.json", "{}\n");
    let synced = env.run(repo.path(), ["sync"]).success();
    insta::assert_snapshot!(
        "refresh-after-upgrade",
        env.normalized_stdout(&synced)
            .replace(&repo.head(), "[SHA]")
    );

    assert_eq!(
        schemas(&repo),
        schemas(&current),
        "the schemas are the installed instrukt's"
    );
    assert_eq!(repo.git(["status", "--porcelain"]), "");
    for file in DESCRIBED {
        assert_eq!(
            repo.read(file).lines().next(),
            current.read(file).lines().next(),
            "{file} still points at its refreshed schema"
        );
        assert!(schema_of(&repo, file).is_file());
    }

    // A developer's subsequent commit corrects an outdated modeline.
    let layer =
        repo.read("instrukt.yaml")
            .replacen("instrukt.schema.json", "config.schema.json", 1);
    repo.write("instrukt.yaml", &layer);
    env.run(repo.path(), ["sync"]).success();
    assert_eq!(
        repo.read("instrukt.yaml"),
        layer,
        "sync writes no committed file"
    );
    repo.commit("keep working");
    for file in DESCRIBED {
        assert_eq!(
            repo.git(["show", &format!("HEAD:{file}")]).lines().next(),
            current.read(file).lines().next(),
            "{file} points at its schema"
        );
    }
    assert_eq!(repo.git(["status", "--porcelain"]), "");
}

#[test]
fn a_refresh_that_cannot_write_fails_the_sync_and_the_next_sync_tries_again() {
    let env = TestEnv::new();
    let repo = authored(&env, "demo");
    env.run(repo.path(), ["init"]).success();
    repo.commit("adopt instrukt");
    let dir = repo.path().join(".instrukt/schemas");
    std::fs::write(dir.join("instrukt.schema.json"), "{}\n").unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let failed = env.run(repo.path(), ["sync"]).failure();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    insta::assert_snapshot!(
        "unwritable-schemas",
        without_temporary_names(&env.normalized_stderr(&failed))
    );
    let record = env.instrukt_home().join("state/publication/demo.yaml");
    assert!(!record.exists(), "no published commit is recorded");

    let next = env.run(repo.path(), ["sync"]).success();
    insta::assert_snapshot!(
        "next-sync-refreshes",
        env.normalized_stdout(&next).replace(&repo.head(), "[SHA]")
    );
    assert!(record.exists(), "the next sync publishes");

    // A refresh that fails part-way puts back what it changed before: the
    // schema it replaced is the link again, pointing where it pointed.
    let moved = env.path("system-index.schema.json");
    std::fs::rename(dir.join("system-index.schema.json"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, dir.join("system-index.schema.json")).unwrap();
    let moved_bytes = std::fs::read(&moved).unwrap();
    std::fs::remove_file(dir.join("domain-index.schema.json")).unwrap();
    std::fs::create_dir(dir.join("domain-index.schema.json")).unwrap();
    env.run(repo.path(), ["sync"]).failure();
    assert_eq!(
        std::fs::read_link(dir.join("system-index.schema.json")).unwrap(),
        moved
    );
    assert_eq!(std::fs::read(&moved).unwrap(), moved_bytes);
    std::fs::remove_dir(dir.join("domain-index.schema.json")).unwrap();
    std::fs::remove_file(dir.join("system-index.schema.json")).unwrap();
    std::fs::rename(&moved, dir.join("system-index.schema.json")).unwrap();
    env.run(repo.path(), ["sync"]).success();

    // A sync that fails after the refresh puts the schemas' directory back
    // as the link it was.
    let elsewhere = env.path("schemas-elsewhere");
    std::fs::rename(&dir, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
    let kept: Vec<Vec<u8>> = SCHEMAS
        .iter()
        .map(|name| std::fs::read(elsewhere.join(name)).unwrap())
        .collect();
    std::fs::remove_file(&record).unwrap();
    std::fs::create_dir(&record).unwrap();
    env.run(repo.path(), ["sync"]).failure();
    assert_eq!(std::fs::read_link(&dir).unwrap(), elsewhere);
    let after: Vec<Vec<u8>> = SCHEMAS
        .iter()
        .map(|name| std::fs::read(elsewhere.join(name)).unwrap())
        .collect();
    assert_eq!(after, kept);
}

#[test]
fn global_config_schema_projects_ordered_screening_array_and_keeps_project_schema_global_free() {
    let env = TestEnv::new();
    let repo = authored(&env, "demo");
    validation_context(&env, &repo);
    env.run(repo.path(), ["init"]).success();

    // Repository-generated project schema excludes global-only `llm`.
    let project_schema: serde_json::Value = serde_json::from_slice(
        &std::fs::read(repo.path().join(".instrukt/schemas/instrukt.schema.json")).unwrap(),
    )
    .unwrap();
    assert!(project_schema["properties"].get("llm").is_none());

    // Global JSON schema describes `llm.screening` as a non-empty array of endpoint objects
    // while keeping `llm.transcription` as a single endpoint object.
    let out = env
        .run(env.home(), ["config", "schema", "--global", "--json"])
        .success();
    let global_schema: serde_json::Value =
        serde_json::from_slice(&out.get_output().stdout).unwrap();
    let screening = &global_schema["properties"]["llm"]["properties"]["screening"];
    assert_eq!(screening["type"], "array");
    assert_eq!(screening["minItems"], 1);
    assert_eq!(screening["items"]["type"], "object");
    assert_eq!(screening["items"]["additionalProperties"], false);
    assert!(screening["items"]["properties"].get("url").is_some());
    assert!(screening["items"]["properties"].get("model").is_some());
    assert!(screening["items"]["properties"].get("api_key").is_some());
    assert_eq!(
        screening["items"]["properties"]["timeout"]["default"],
        instrukt_core::config::DEFAULT_LLM_TIMEOUT_SECS
    );
    let transcription = &global_schema["properties"]["llm"]["properties"]["transcription"];
    assert_eq!(transcription["type"], "object");
    assert_eq!(
        transcription["properties"]["timeout"]["default"],
        instrukt_core::config::DEFAULT_TRANSCRIPTION_TIMEOUT_SECS
    );
}
