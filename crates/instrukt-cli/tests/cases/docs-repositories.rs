//! Docs repositories: a computer's doctrine comes from adopted projects
//! that publish domains
//! (`docs/project/spec/feature/publication/docs-repositories.md`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use crate::common;
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use std::path::Path;

use assert_cmd::assert::Assert;
use common::{Repo, TestEnv};
use instrukt_core::repository::{Hook, SyncOutcome};
use sha2::{Digest, Sha256};

/// A computer whose `PATH` holds the built `instrukt`, as an installed one
/// would: an adopted repository's hook sections and docs filter call it by
/// name.
fn machine() -> TestEnv {
    let mut env = TestEnv::new();
    let bin = Path::new(env!("CARGO_BIN_EXE_instrukt")).parent().unwrap();
    let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
    env.set_env("PATH", &path);
    env
}

/// A policy snippet with every required section.
fn policy(title: &str, rule: &str) -> String {
    format!(
        "---\ndescription: The {title} policy.\n---\n\n# {title} — Policy\n\n\
         ## Rules\n\n{rule}\n\n## Rationale\n\nBecause.\n\n## Scope\n\nAll work.\n\n\
         ## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n"
    )
}

/// A project layer declaring `slug`, with `extra` lines.
fn layer(slug: &str, extra: &str) -> String {
    format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: {slug}\n{extra}")
}

/// A docs repository `name` on its remote, publishing each of `domains`
/// with an index that expands its one policy; `rule` is the wording of
/// those policies.
fn docs_repository(env: &TestEnv, name: &str, domains: &[&str], rule: &str) -> std::path::PathBuf {
    let remote = env.bare_remote(name);
    let author = env.git_repo(&format!("{name}-author"));
    author.write("instrukt.yaml", &layer(name, ""));
    for domain in domains {
        let description = if *domain == "system" {
            String::new()
        } else {
            format!("description: The {domain} doctrine\n")
        };
        author
            .write(
                &format!("{}/policy/rules.md", common::position_dir(domain)),
                &policy(&format!("{domain} rules"), rule),
            )
            .write(
                &format!("{}/index.yaml", common::position_dir(domain)),
                &format!("{description}compression: off\nexpanded:\n  - {domain}/policy/rules\n"),
            );
    }
    author.commit("doctrine");
    author.git(["remote", "add", "origin", remote.to_str().unwrap()]);
    author.git(["push", "--quiet", "origin", "main"]);
    remote
}

/// Clones the docs repository at `remote` as `name`, adopts it and runs its
/// publication.
fn adopt(env: &TestEnv, remote: &Path, name: &str) -> (Repo, Assert) {
    let clone = env.clone_repo(remote, name);
    env.run(clone.path(), ["init"]).success();
    let synced = env.run(clone.path(), ["sync"]);
    (clone, synced)
}

/// A project that is not a docs repository: its index expands a concept
/// of its own that requires the sdlc domain.
fn consumer(env: &TestEnv) -> Repo {
    let app = env.git_repo("app");
    app.write("instrukt.yaml", &layer("app", ""))
        .write(
            "docs/project/index.yaml",
            "compression: off\nexpanded:\n  - project/app/concept/way\n",
        )
        .write(
            "docs/project/concept/way.md",
            "---\ndescription: How the app is built.\n---\n\n# Way — Concept\n\n\
             ## Required reads\n\n- sdlc\n\n## What\n\nOur way.\n\n## Why\n\nTo ship.\n",
        );
    app.commit("app");
    app
}

/// Whether `path` is a symbolic link itself.
#[cfg(unix)]
fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .unwrap()
        .file_type()
        .is_symlink()
}

// spec: project/instrukt/spec/feature/publication/docs-repositories UC-DOR1
#[cfg(unix)]
#[test]
fn a_developer_gives_their_computer_its_doctrine() {
    // Given a docs repository holding `system` and `sdlc`, a consumer
    // project, and agent runtimes T3 has configured, which a dotfiles user
    // keeps elsewhere: `~/.claude` links to a directory whose `CLAUDE.md`
    // another tool wrote and whose `settings.json` is not an object;
    // `~/.codex/AGENTS.md` links to a dotfiles file; Antigravity's old
    // settings file links into the dotfiles directory.
    let env = machine();
    let home = env.home();
    crate::fixtures::t3::FakeT3::create(&env);
    common::t3_readiness::configure(
        &env,
        ["claudeAgent", "codex"]
            .map(|driver| common::t3_readiness::provider(driver, driver, true))
            .to_vec(),
        serde_json::json!({}),
    );
    let dotfiles = env.path("dotfiles");
    std::fs::create_dir_all(dotfiles.join("claude")).unwrap();
    let another_tools_text = "# Written by another tool\n\nAnswer in haiku.\n";
    std::fs::write(dotfiles.join("claude/CLAUDE.md"), another_tools_text).unwrap();
    std::fs::write(dotfiles.join("claude/settings.json"), "[1, 2]\n").unwrap();
    std::os::unix::fs::symlink(dotfiles.join("claude"), home.join(".claude")).unwrap();
    let codex_dotfile = "# My codex notes\n";
    std::fs::write(dotfiles.join("codex-AGENTS.md"), codex_dotfile).unwrap();
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::os::unix::fs::symlink(
        dotfiles.join("codex-AGENTS.md"),
        home.join(".codex/AGENTS.md"),
    )
    .unwrap();
    let antigravity_settings = "{\"general\": {\"checkpointing\": true}}\n";
    std::fs::write(dotfiles.join("antigravity.json"), antigravity_settings).unwrap();
    std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
    std::os::unix::fs::symlink(
        dotfiles.join("antigravity.json"),
        home.join(".gemini/antigravity-cli/settings.json"),
    )
    .unwrap();
    let remote = docs_repository(
        &env,
        "doctrine",
        &["system", "sdlc", "company-base", "company-base-extra"],
        "Test first.",
    );
    let author = env.clone_repo(&remote, "release-author");
    let company_policy = author.read("docs/domain/company-base/policy/rules.md");
    let digest = hex::encode(Sha256::digest(
        company_policy.split_once("\n---\n").unwrap().1.as_bytes(),
    ));
    let company_index = "# yaml-language-server: $schema=../../../.instrukt/schemas/domain-index.schema.json\n\
        description: Company-only release knowledge.\nskill: false\n\
        expanded: [company-base/policy/rules]\n";
    let metadata = "plugin_description: Company knowledge.\nskill_description: Company work.\n";
    let company_unit =
        format!("---\nsource_sha256: {digest}\nmodel: test-model\n---\n- MUST test first\n");
    author
        .write("docs/domain/company-base/index.yaml", company_index)
        .write(
            "docs/domain/company-base/_publication/company.yaml",
            metadata,
        )
        .write(
            "docs/_compressed/domain/company-base/policy/rules.md",
            &company_unit,
        )
        .write(
            "docs/domain/company-base-extra/index.yaml",
            "description: The company-base-extra doctrine\ncompression: off\nskill: false\n\
             expanded: [company-base-extra/policy/rules]\n",
        );
    author.commit("keep release knowledge separate from ordinary doctrine");
    author.git(["push", "--quiet", "origin", "main"]);
    let app = consumer(&env);

    // When the developer clones and adopts the docs repository, the sync
    // succeeds.
    let (doctrine, synced) = adopt(&env, &remote, "doctrine");
    let synced = synced.success();

    let published = env.instrukt_home().join("docs");
    assert!(!published.join("company-base").exists());
    assert!(
        published
            .join("company-base-extra/policy/rules.md")
            .is_file()
    );
    assert!(
        !env.instrukt_home()
            .join("state/publication/claims/company-base.yaml")
            .exists()
    );
    assert_eq!(
        std::fs::read(doctrine.path().join("docs/domain/company-base/index.yaml")).unwrap(),
        company_index.as_bytes()
    );
    assert_eq!(
        std::fs::read(
            doctrine
                .path()
                .join("docs/domain/company-base/policy/rules.md")
        )
        .unwrap(),
        company_policy.as_bytes()
    );
    assert_eq!(
        std::fs::read(
            doctrine
                .path()
                .join("docs/domain/company-base/_publication/company.yaml")
        )
        .unwrap(),
        metadata.as_bytes()
    );
    assert_eq!(
        std::fs::read(
            doctrine
                .path()
                .join("docs/_compressed/domain/company-base/policy/rules.md")
        )
        .unwrap(),
        company_unit.as_bytes()
    );

    // Its doctrine is published.
    let domains = env.run(app.path(), ["docs", "index"]).success();
    insta::assert_snapshot!("published-domains", env.normalized_stdout(&domains));

    // Every supported agent starts with the always-on doctrine and a line
    // for each domain; the other tool's text is gone.
    let read = |path: &Path| std::fs::read_to_string(path).unwrap();
    let claude = read(&home.join(".claude/CLAUDE.md"));
    insta::assert_snapshot!("global-baseline", claude);
    assert!(
        is_link(&home.join(".claude")),
        "a directory publication does not own is used as it resolves"
    );
    assert!(!is_link(&home.join(".codex/AGENTS.md")));
    assert_eq!(read(&home.join(".codex/AGENTS.md")), claude);
    assert_eq!(read(&dotfiles.join("codex-AGENTS.md")), codex_dotfile);
    // Default-only Antigravity is not a relocated delivery fixture.
    assert!(!home.join(".gemini/AGENTS.md").exists());

    // Settings: nothing is written to either, nor through the link.
    assert_eq!(read(&dotfiles.join("claude/settings.json")), "[1, 2]\n");
    assert!(is_link(&home.join(".gemini/antigravity-cli/settings.json")));
    assert_eq!(
        read(&dotfiles.join("antigravity.json")),
        antigravity_settings
    );

    // The report names each destination written with its program, the
    // replaced link and each settings file left with its reason; a second
    // sync of the unchanged main names every destination as current.
    let head = doctrine.head();
    insta::assert_snapshot!(
        "first-sync-report",
        env.normalized_stdout(&synced).replace(&head, "[SHA]")
    );
    let again = env.run(doctrine.path(), ["sync"]).success();
    insta::assert_snapshot!(
        "second-sync-report",
        env.normalized_stdout(&again).replace(&head, "[SHA]")
    );

    // Agents in another project read that doctrine.
    let got = env
        .run(app.path(), ["docs", "get", "sdlc/policy/rules"])
        .success();
    insta::assert_snapshot!("consumer-reads-doctrine", env.normalized_stdout(&got));
    env.run(app.path(), ["hooks", "install"]).success();
    app.commit("instructions");
    env.finished_hook_run(app.path(), Hook::PostCommit);
    insta::assert_snapshot!("consumer-instructions", app.git(["show", "HEAD:AGENTS.md"]));
}

// spec: project/instrukt/spec/feature/publication/docs-repositories UC-DOR2
#[test]
fn a_developer_brings_their_own_doctrine() {
    let env = machine();
    let doctrine = docs_repository(&env, "doctrine", &["system", "sdlc"], "Test first.");
    let (first, synced) = adopt(&env, &doctrine, "doctrine");
    synced.success();
    let own = docs_repository(&env, "mydocs", &["sdlc"], "Ship daily.");
    let (mine, refused) = adopt(&env, &own, "mydocs");
    let refused = refused.failure();
    insta::assert_snapshot!(
        "claim-refused",
        env.normalized_stderr(&refused)
            .replace(&mine.head(), "[SHA]")
    );

    first.write("instrukt.yaml", &layer("doctrine", ""));
    std::fs::remove_dir_all(first.path().join("docs/domain/sdlc")).unwrap();
    // Only the retirement is committed; what init added stays uncommitted.
    first.git(["add", "--all", "instrukt.yaml", "docs"]);
    first.git(["commit", "--quiet", "-m", "stop publishing sdlc"]);
    let retracted = env.finished_hook_run(first.path(), Hook::PostCommit);
    assert!(
        matches!(
            retracted.sync,
            Some(SyncOutcome::Finished {
                exit_code: Some(0),
                ..
            })
        ),
        "{:?}",
        retracted.sync
    );
    env.run(mine.path(), ["sync"]).success();

    let app = consumer(&env);
    let read = env
        .run(app.path(), ["docs", "get", "sdlc/policy/rules"])
        .success();
    insta::assert_snapshot!("consumer-reads-own-doctrine", env.normalized_stdout(&read));
}

/// A project with `todos` on whose `workflow.domain` names `flows`, which
/// no repository on the computer publishes.
fn workflow_consumer(env: &TestEnv) -> Repo {
    let app = env.git_repo("app");
    app.write(
        "instrukt.yaml",
        &layer("app", "modules: {todos: true}\nworkflow: {domain: flows}\n"),
    )
    .write("docs/project/policy/house.md", &policy("House", "Be kind."));
    app.commit("app");
    app
}

// spec: project/instrukt/spec/feature/publication/docs-repositories UC-DOR3
#[test]
fn a_project_needing_unpublished_doctrine_is_told_what_to_adopt() {
    let env = machine();
    let app = workflow_consumer(&env);

    let refused = env.run(app.path(), ["docs", "validate"]).failure();
    insta::assert_snapshot!(env.normalized_stderr(&refused), @"instrukt: domain `flows` is not published on this computer, but `workflow.domain` needs it; adopt a docs repository that publishes it");
    let refused = env.run(app.path(), ["sync"]).failure();
    insta::assert_snapshot!(env.normalized_stderr(&refused), @"instrukt: domain `flows` is not published on this computer, but `workflow.domain` needs it; adopt a docs repository that publishes it");
}

#[test]
fn publication_checks_workflow_domain_using_committed_todos_switch() {
    let env = machine();
    let app = workflow_consumer(&env);

    // Publishing reads the todos switch from committed main, not the
    // working tree.
    app.write(
        "instrukt.yaml",
        &layer(
            "app",
            "modules: {todos: false}\nworkflow: {domain: flows}\n",
        ),
    );
    let refused = env.run(app.path(), ["sync"]).failure();
    insta::assert_snapshot!(env.normalized_stderr(&refused), @"instrukt: domain `flows` is not published on this computer, but `workflow.domain` needs it; adopt a docs repository that publishes it");
}

/// A project whose local concept requires a snippet of `flows`, which no
/// repository on the computer publishes.
fn dependent_consumer(env: &TestEnv) -> Repo {
    let app = env.git_repo("app");
    app.write("instrukt.yaml", &layer("app", ""))
        .write(
            "docs/project/concept/flow.md",
            "---\ndescription: How work flows here.\n---\n\n# Flow — Concept\n\n\
         ## Required reads\n\n- flows/policy/rules\n\n\
         ## What\n\nOur flow.\n\n## Why\n\nTo ship.\n",
        )
        .write(
            "docs/project/index.yaml",
            "listed: [project/app/concept/flow]\n",
        );
    app.commit("app");
    app
}

#[test]
fn validation_and_publication_report_the_snippet_that_requires_an_unpublished_domain() {
    let env = machine();
    let app = dependent_consumer(&env);
    let refused = env.run(app.path(), ["docs", "validate"]).failure();
    insta::assert_snapshot!(env.normalized_stdout(&refused), @"docs/project/concept/flow.md: reference-domain-unpublished: flows/policy/rules: domain `flows` is not published on this computer; adopt a docs repository that publishes it");
    let refused = env.run(app.path(), ["sync"]).failure();
    insta::assert_snapshot!(env.normalized_stdout(&refused), @"docs/project/concept/flow.md: reference-domain-unpublished: flows/policy/rules: domain `flows` is not published on this computer; adopt a docs repository that publishes it");
}

// spec: project/instrukt/spec/feature/publication/docs-repositories UC-DOR4
#[test]
fn host_scoped_domains_publish_on_hosts_and_stay_excluded_on_company_guests() {
    use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
    use instrukt_core::home::Home;
    use instrukt_core::ids::DomainName;
    use instrukt_core::publication::position_owners;

    let env = machine();
    let home = Home::at_user_home(env.home().to_path_buf());
    let claude_home = env.home().join(".claude");
    crate::fixtures::t3::FakeT3::create(&env);
    common::t3_readiness::configure(
        &env,
        vec![common::t3_readiness::provider(
            "claudeAgent",
            "claudeAgent",
            true,
        )],
        serde_json::json!({}),
    );

    // 1. Checkout publication path (`instrukt sync` + `instrukt init` + `instrukt docs validate`).
    let docs = env.git_repo("platform-docs");
    docs.write(
        "instrukt.yaml",
        &layer("platform-docs", "modules: {todos: false}\n"),
    )
    .write(
        "docs/system/index.yaml",
        "compression: off\nexpanded:\n  - system/policy/core\n",
    )
    .write("docs/system/policy/core.md", &policy("Core", "Stay safe."))
    .write(
        "docs/domain/general/index.yaml",
        "description: General doctrine.\ncompression: off\nexpanded:\n  - general/policy/shared\n",
    )
    .write(
        "docs/domain/general/policy/shared.md",
        &policy("Shared", "Shared rule."),
    )
    .write(
        "docs/domain/ops/index.yaml",
        "description: Host-only operations.\ncompression: off\nskill: false\npublish: host\nexpanded:\n  - ops/policy/host\n",
    )
    .write("docs/domain/ops/policy/host.md", &policy("Host", "Host rule."));
    docs.commit("platform doctrine");

    // Standard host (no installation.guest set): publishes `ops` and advertises `# Ops`.
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\n"),
    )
    .unwrap();
    env.run(docs.path(), ["init"]).success();
    env.run(docs.path(), ["sync"]).success();

    let ops = DomainName::parse("ops").unwrap();
    let general = DomainName::parse("general").unwrap();
    assert!(position_owners(&home).unwrap().contains_key(&ops));
    assert!(home.domain_dir(&ops).is_dir());
    let claude_md = claude_home.join("CLAUDE.md");
    assert!(
        std::fs::read_to_string(&claude_md)
            .unwrap()
            .contains("# Ops")
    );

    // Enable installation.guest: sync retracts `ops` and drops `# Ops`, while `general` remains.
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\ninstallation: {{guest: true}}\n"
        ),
    )
    .unwrap();
    env.run(docs.path(), ["sync"]).success();
    assert!(!position_owners(&home).unwrap().contains_key(&ops));
    assert!(position_owners(&home).unwrap().contains_key(&general));
    assert!(!home.domain_dir(&ops).exists());
    assert!(
        !std::fs::read_to_string(&claude_md)
            .unwrap()
            .contains("# Ops")
    );
    assert!(
        std::fs::read_to_string(&claude_md)
            .unwrap()
            .contains("# General")
    );

    // Adoption claims preview (`instrukt init`) omits `ops` on a guest.
    let init_guest = env.run(docs.path(), ["init"]).success();
    assert!(
        !env.normalized_stdout(&init_guest)
            .contains("docs/domain/ops/")
    );

    // `instrukt docs validate` still validates `publish: host` domains on a guest.
    docs.write(
        "docs/domain/ops/index.yaml",
        "description: Host-only operations.\ncompression: off\nskill: false\npublish: invalid\n",
    );
    let invalid = env.run(docs.path(), ["docs", "validate"]).failure();
    let invalid_out = env.normalized_stdout(&invalid);
    assert!(
        invalid_out.contains("publish:")
            && invalid_out.contains("is not a publish scope (expected `all` or `host`)"),
        "unexpected validation output:\n{invalid_out}"
    );
    docs.write(
        "docs/domain/ops/index.yaml",
        "description: Host-only operations.\ncompression: off\nskill: false\npublish: host\nexpanded:\n  - ops/policy/host\n",
    );
    env.run(docs.path(), ["docs", "validate"]).success();

    // Turning installation.guest back off restores `ops` and `# Ops`.
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\ninstallation: {{guest: false}}\n"
        ),
    )
    .unwrap();
    env.run(docs.path(), ["sync"]).success();
    assert!(position_owners(&home).unwrap().contains_key(&ops));
    assert!(home.domain_dir(&ops).is_dir());
    assert!(
        std::fs::read_to_string(&claude_md)
            .unwrap()
            .contains("# Ops")
    );

    // 2. Release-carried platform docs path (`instrukt install` + `instrukt install --check`
    //    and `converge_release_docs` / `inspect_release_docs` with a `publish: host` domain).
    let guest_env = machine();
    let guest_home = Home::at_user_home(guest_env.home().to_path_buf());
    std::fs::create_dir_all(guest_env.instrukt_home()).unwrap();
    std::fs::write(
        guest_env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\ninstallation: {{guest: true}}\n"
        ),
    )
    .unwrap();
    guest_env.run(guest_env.home(), ["install"]).success();
    assert!(position_owners(&guest_home).unwrap().contains_key(&general));
    guest_env
        .run(guest_env.home(), ["install", "--check"])
        .success();
    if instrukt_platform_docs::host_positions().contains(&"ops") {
        assert!(!position_owners(&guest_home).unwrap().contains_key(&ops));
        assert!(!guest_home.domain_dir(&ops).exists());

        // Flipping guest back off on the release-installed machine makes `--check`
        // report `ops` missing and `install` publish it cleanly.
        std::fs::write(
            guest_env.instrukt_home().join("instrukt.yaml"),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\ninstallation: {{guest: false}}\n"
            ),
        )
        .unwrap();
        guest_env
            .run(guest_env.home(), ["install", "--check"])
            .failure();
        guest_env.run(guest_env.home(), ["install"]).success();
        assert!(position_owners(&guest_home).unwrap().contains_key(&ops));
        assert!(guest_home.domain_dir(&ops).is_dir());
        guest_env
            .run(guest_env.home(), ["install", "--check"])
            .success();
    }

    // Exercise release-carried `publish: host` filtering directly regardless of
    // whether the embedded `ops` index has flipped in the two-stage rollout.
    let release_env = machine();
    let release_home = Home::at_user_home(release_env.home().to_path_buf());
    std::fs::create_dir_all(release_env.instrukt_home()).unwrap();
    std::fs::write(
        release_env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\ninstallation: {{guest: true}}\n"
        ),
    )
    .unwrap();
    let release_source = instrukt_core::publication::ReleaseDocsSource::from_entries(
        [
            (
                "docs/system/index.yaml",
                b"compression: off\nexpanded:\n  - system/policy/core\n".as_slice(),
            ),
            (
                "docs/system/policy/core.md",
                policy("Core", "Stay safe.").as_bytes(),
            ),
            (
                "docs/domain/general/index.yaml",
                b"description: General.\ncompression: off\n".as_slice(),
            ),
            (
                "docs/domain/ops/index.yaml",
                b"description: Host ops.\ncompression: off\nskill: false\npublish: host\n"
                    .as_slice(),
            ),
        ],
        "0.1.0",
        Some("0123456789abcdef0123456789abcdef01234567"),
    )
    .unwrap();
    let release_manifest =
        instrukt_core::publication::ReleaseDocsManifest::from_source(&release_source);
    let now = jiff::Timestamp::from_second(1_770_000_000).unwrap();
    let wiring = instrukt_core::interfaces::CoreWiring::default();
    instrukt_core::publication::converge_release_docs(&release_home, &release_source, &wiring, now)
        .unwrap();
    assert!(!position_owners(&release_home).unwrap().contains_key(&ops));
    assert!(
        position_owners(&release_home)
            .unwrap()
            .contains_key(&general)
    );
    assert!(
        instrukt_core::publication::inspect_release_docs(&release_home, &release_manifest)
            .unwrap()
            .is_current()
    );
    std::fs::write(
        release_env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\ninstallation: {{guest: false}}\n"
        ),
    )
    .unwrap();
    assert!(
        !instrukt_core::publication::inspect_release_docs(&release_home, &release_manifest)
            .unwrap()
            .is_current()
    );
    instrukt_core::publication::converge_release_docs(&release_home, &release_source, &wiring, now)
        .unwrap();
    assert!(position_owners(&release_home).unwrap().contains_key(&ops));
    assert!(
        instrukt_core::publication::inspect_release_docs(&release_home, &release_manifest)
            .unwrap()
            .is_current()
    );
}
