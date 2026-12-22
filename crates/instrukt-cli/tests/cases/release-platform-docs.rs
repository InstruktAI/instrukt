//! Release-carried platform documentation published by `instrukt install`
//! (`docs/project/spec/domain/publication.md`,
//! `docs/project/spec/feature/runner/module-installation.md`).

use crate::common::TestEnv;
use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use instrukt_core::home::Home;
use instrukt_core::ids::{DomainName, ProjectSlug};
use instrukt_core::index::{GlobalIndex, IndexEntry, IndexScope};
use instrukt_core::publication::{PublishedRecord, RELEASE_OWNER, ReleaseRecord, position_owners};
use serde_json::Value;

fn home(env: &TestEnv) -> Home {
    Home::at_user_home(env.home().to_path_buf())
}

fn disable_history(env: &TestEnv) -> std::io::Result<()> {
    let dir = env.instrukt_home();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\n"),
    )
}

fn policy(title: &str) -> String {
    format!(
        "---\ndescription: The {title} policy.\n---\n\n# {title} — Policy\n\n\
         ## Rules\n\nFollow {title}.\n\n## Rationale\n\nBecause.\n\n## Scope\n\nAll.\n\n\
         ## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n"
    )
}

#[test]
fn checkoutless_install_publishes_platform_docs_and_serves_docs_and_status() {
    let env = TestEnv::new();
    disable_history(&env).unwrap();

    // Before install, --check reports missing release platform docs.
    let pre = env
        .run(env.home(), ["install", "--check", "--json"])
        .failure();
    let pre_json: Value = serde_json::from_slice(&pre.get_output().stdout).unwrap();
    let findings = pre_json["findings"].as_array().unwrap();
    assert!(
        findings.iter().any(|f| {
            f.as_str()
                .is_some_and(|d| d.contains("platform docs:") && d.contains("is missing"))
        }),
        "expected missing platform docs finding, got: {pre_json}"
    );

    // First install publishes every platform position from the binary.
    let installed = env.run(env.home(), ["install", "--json"]).success();
    let installed_json: Value = serde_json::from_slice(&installed.get_output().stdout).unwrap();
    assert!(
        installed_json["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "platform docs" && r["disposition"] == "installed"),
        "expected installed platform docs resource, got: {installed_json}"
    );

    // Check passes and second install is an idempotent reuse.
    let checked = env
        .run(env.home(), ["install", "--check", "--json"])
        .success();
    let checked_json: Value = serde_json::from_slice(&checked.get_output().stdout).unwrap();
    assert!(
        checked_json["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "platform docs" && r["disposition"] == "reused"),
        "expected reused platform docs in check, got: {checked_json}"
    );
    let rerun = env.run(env.home(), ["install", "--json"]).success();
    let rerun_json: Value = serde_json::from_slice(&rerun.get_output().stdout).unwrap();
    assert!(
        rerun_json["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "platform docs" && r["disposition"] == "reused"),
        "expected reused platform docs on idempotent install, got: {rerun_json}"
    );

    // Ownership, provenance, workflow files, and company-base exclusion.
    let h = home(&env);
    let owners = position_owners(&h).unwrap();
    for expected in ["system", "general", "sdlc", "company", "marketing", "ops"] {
        let domain = DomainName::parse(expected).unwrap();
        assert_eq!(
            owners.get(&domain).map(ProjectSlug::as_str),
            Some(RELEASE_OWNER),
            "expected {expected} owned by {RELEASE_OWNER}"
        );
    }
    assert!(
        !owners.contains_key(&DomainName::parse("company-base").unwrap()),
        "company-base must never be claimed by release platform docs"
    );
    assert!(!h.docs_dir().join("company-base").exists());
    assert!(h.docs_dir().join("sdlc/workflow/workflow.yaml").is_file());
    assert!(
        PublishedRecord::load_all(&h).unwrap().is_empty(),
        "release publication must not create a local checkout PublishedRecord"
    );
    let record = ReleaseRecord::load(&h).unwrap().expect("release record");
    assert_eq!(record.version, instrukt_core::BUILD_VERSION);

    // `instrukt docs index` and `instrukt docs get` work with zero checkouts.
    let idx = env.run(env.home(), ["docs", "index"]).success();
    let idx_out = String::from_utf8_lossy(&idx.get_output().stdout);
    assert!(idx_out.contains("sdlc/procedure/lifecycle/overview"));
    assert!(idx_out.contains("general/principle/stewardship"));
    assert!(!idx_out.contains("company-base/"));

    let domain_idx = env
        .run(env.home(), ["docs", "index", "--domain", "sdlc"])
        .success();
    let domain_idx_out = String::from_utf8_lossy(&domain_idx.get_output().stdout);
    assert!(
        domain_idx_out.contains(&format!(
            "# Source of sdlc: instrukt release {}",
            instrukt_core::BUILD_VERSION
        )),
        "expected release source line, got:\n{domain_idx_out}"
    );

    let general = env
        .run(env.home(), ["docs", "get", "--domain", "general"])
        .success();
    let general_out = String::from_utf8_lossy(&general.get_output().stdout);
    assert!(general_out.contains("general/principle/stewardship"));

    let onboarding = env
        .run(
            env.home(),
            ["docs", "get", "ops/procedure/onboarding", "--closure"],
        )
        .success();
    let onboarding_out = String::from_utf8_lossy(&onboarding.get_output().stdout);
    assert!(onboarding_out.contains("ops/procedure/onboarding"));
    assert!(onboarding_out.contains(&format!(
        "instrukt release {}",
        instrukt_core::BUILD_VERSION
    )));

    // `instrukt status --json` is healthy and reports release provenance cleanly.
    let status = env.run(env.home(), ["status", "--json"]).success();
    let status_json: Value = serde_json::from_slice(&status.get_output().stdout).unwrap();
    let published = status_json["published"].as_array().unwrap();
    assert!(
        published.iter().any(|entry| {
            entry["position"] == "sdlc"
                && entry["owner"] == RELEASE_OWNER
                && entry["source"] == "release"
                && entry["release_version"] == instrukt_core::BUILD_VERSION
                && entry["errors"].as_array().unwrap().is_empty()
        }),
        "expected healthy release entry in status, got: {status_json}"
    );
}

#[test]
fn checkout_supersedes_release_docs_and_retraction_restores_on_install() {
    let env = TestEnv::new();
    disable_history(&env).unwrap();
    env.run(env.home(), ["install"]).success();

    // A local repository publishing `marketing` supersedes the release copy cleanly.
    let repo = env.git_repo("custom-org");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: custom-org\nmodules: {{todos: false}}\n"
        ),
    );
    repo.write(
        "docs/domain/marketing/index.yaml",
        "description: Custom marketing rules.\ncompression: off\nexpanded:\n  - marketing/policy/custom\n",
    );
    repo.write("docs/domain/marketing/policy/custom.md", &policy("Custom"));
    repo.commit("custom marketing");

    // `instrukt init` preview shows marketing supersedes the release copy (not refused)
    // and does not falsely claim global agent files are skipped while release owns `system`.
    let init = env.run(repo.path(), ["init"]).success();
    let init_out = String::from_utf8_lossy(&init.get_output().stdout);
    assert!(
        init_out.contains("supersedes it"),
        "expected init claims preview to report release supersession, got:\n{init_out}"
    );
    assert!(
        !init_out.contains("not written; the repository holds no docs/system/"),
        "expected init claims preview not to report NotHeld while release owns system, got:\n{init_out}"
    );

    // Status inside repo before sync reports conflict: false and supersedes_release: true.
    let pre_status = env.run(repo.path(), ["status", "--json"]).success();
    let pre_status_json: Value = serde_json::from_slice(&pre_status.get_output().stdout).unwrap();
    let positions = pre_status_json["repository"]["positions"]
        .as_array()
        .unwrap();
    assert!(
        positions.iter().any(|p| {
            p["position"] == "marketing"
                && p["owner"] == RELEASE_OWNER
                && p["conflict"] == false
                && p["supersedes_release"] == true
        }),
        "expected non-conflicting supersedes_release position, got: {pre_status_json}"
    );

    // `instrukt sync` takes over `marketing` without disturbing sibling release domains.
    env.run(repo.path(), ["sync"]).success();
    let h = home(&env);
    let owners = position_owners(&h).unwrap();
    assert_eq!(
        owners
            .get(&DomainName::parse("marketing").unwrap())
            .map(ProjectSlug::as_str),
        Some("custom-org")
    );
    assert_eq!(
        owners
            .get(&DomainName::parse("sdlc").unwrap())
            .map(ProjectSlug::as_str),
        Some(RELEASE_OWNER)
    );
    let custom = env
        .run(env.home(), ["docs", "get", "marketing/policy/custom"])
        .success();
    assert!(String::from_utf8_lossy(&custom.get_output().stdout).contains("Follow Custom."));

    // Re-running `instrukt install` preserves checkout precedence for `marketing`.
    env.run(env.home(), ["install"]).success();
    assert_eq!(
        position_owners(&h)
            .unwrap()
            .get(&DomainName::parse("marketing").unwrap())
            .map(ProjectSlug::as_str),
        Some("custom-org")
    );
    env.run(env.home(), ["docs", "get", "marketing/policy/custom"])
        .success();

    // Retracting `marketing` from the checkout leaves it missing until next `instrukt install`.
    std::fs::remove_dir_all(repo.path().join("docs/domain/marketing")).unwrap();
    repo.commit("retract marketing");
    env.run(repo.path(), ["sync"]).success();
    assert!(
        !position_owners(&h)
            .unwrap()
            .contains_key(&DomainName::parse("marketing").unwrap())
    );
    env.run(env.home(), ["install", "--check"]).failure();

    // Next `instrukt install` restores the release copy of `marketing`.
    env.run(env.home(), ["install"]).success();
    assert_eq!(
        position_owners(&h)
            .unwrap()
            .get(&DomainName::parse("marketing").unwrap())
            .map(ProjectSlug::as_str),
        Some(RELEASE_OWNER)
    );
    env.run(env.home(), ["install", "--check"]).success();
}

#[test]
fn stale_and_retired_release_docs_are_updated_and_retracted_on_install() {
    let env = TestEnv::new();
    disable_history(&env).unwrap();
    env.run(env.home(), ["install"]).success();
    let h = home(&env);

    // Simulate an older release digest plus a retired release-owned domain.
    std::fs::write(
        h.release_publication_record(),
        "version: 0.0.1-old\ndigest: deadbeef\n",
    )
    .unwrap();
    let retired_dir = h.docs_dir().join("legacy-retired");
    std::fs::create_dir_all(retired_dir.join("policy")).unwrap();
    std::fs::write(retired_dir.join("policy/old.md"), policy("Old")).unwrap();
    std::fs::write(
        h.claims_dir().join("legacy-retired.yaml"),
        format!("position: legacy-retired\nowner: {RELEASE_OWNER}\n"),
    )
    .unwrap();
    let mut idx = GlobalIndex::load(&h).unwrap().unwrap();
    idx.snippets.push(IndexEntry {
        id: instrukt_core::ids::SnippetId::parse("legacy-retired/policy/old").unwrap(),
        description: "Old.".into(),
        taxonomy: "policy".into(),
        scope: IndexScope::Global,
        domain: "legacy-retired".into(),
        path: "legacy-retired/policy/old.md".into(),
        source_project: ProjectSlug::release_owner(),
        visibility: Some("local".into()),
        delivered_by: Vec::new(),
        superseded_by: Vec::new(),
        activation_trigger: None,
        role: None,
        subscriptions: Vec::new(),
        subscription_home: None,
        subscription_identity: Default::default(),
        subscription_attendance: Default::default(),
        required_reads: Vec::new(),
        parameters: Vec::new(),
        interruptible: false,
        default_schedule: None,
        default_catch_up: None,
        default_subscriptions: Vec::new(),
        jail: None,
        content_sha256: None,
        compressed_source_sha256: None,
        compressed_content_sha256: None,
    });
    std::fs::write(h.index_file(), serde_yaml_ng::to_string(&idx).unwrap()).unwrap();

    // `--check` flags both stale platform docs and the retired release domain.
    let check = env
        .run(env.home(), ["install", "--check", "--json"])
        .failure();
    let check_json: Value = serde_json::from_slice(&check.get_output().stdout).unwrap();
    let finding_text: String = check_json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        finding_text.contains("is out of date") && finding_text.contains("legacy-retired"),
        "expected stale + retired findings, got:\n{finding_text}"
    );

    // `instrukt install` refreshes current positions and retracts `legacy-retired`.
    env.run(env.home(), ["install"]).success();
    assert!(!retired_dir.exists());
    assert!(!h.claims_dir().join("legacy-retired.yaml").exists());
    let updated_idx = GlobalIndex::load(&h).unwrap().unwrap();
    assert!(
        !updated_idx
            .snippets
            .iter()
            .any(|e| e.domain == "legacy-retired")
    );
    let record = ReleaseRecord::load(&h).unwrap().unwrap();
    assert_eq!(record.version, instrukt_core::BUILD_VERSION);
    assert_ne!(record.digest, "deadbeef");
    env.run(env.home(), ["install", "--check"]).success();
}

#[test]
fn project_config_refuses_reserved_instrukt_release_slug() {
    let env = TestEnv::new();
    let repo = env.git_repo("reserved-slug");
    repo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: {RELEASE_OWNER}\n"),
    );
    repo.commit("reserved slug");

    let validate = env.run(repo.path(), ["config", "validate"]).failure();
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&validate.get_output().stdout),
        String::from_utf8_lossy(&validate.get_output().stderr),
    );
    assert!(
        combined.contains(RELEASE_OWNER) && combined.contains("reserved"),
        "expected reserved project slug finding, got:\n{combined}"
    );
    env.run(repo.path(), ["sync"]).failure();
}

#[test]
fn embedded_platform_docs_match_workspace_platform_trees() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut expected = Vec::new();
    fn walk(root: &std::path::Path, rel: &str, out: &mut Vec<String>) {
        let dir = root.join(rel);
        if !dir.is_dir() {
            return;
        }
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            let child = format!("{rel}/{name}");
            if entry.file_type().unwrap().is_dir() {
                walk(root, &child, out);
            } else {
                out.push(child);
            }
        }
    }
    walk(&root, "docs/system", &mut expected);
    walk(&root, "docs/_compressed/system", &mut expected);
    for entry in std::fs::read_dir(root.join("docs/domain")).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if name == "company-base" || name.starts_with('_') {
            continue;
        }
        walk(&root, &format!("docs/domain/{name}"), &mut expected);
        walk(
            &root,
            &format!("docs/_compressed/domain/{name}"),
            &mut expected,
        );
    }
    expected.sort();
    let actual: Vec<&str> = instrukt_platform_docs::files()
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(actual, expected);

    // Precomputed compile-time digest and position list must match runtime
    // decoding of the embedded tree byte-for-byte.
    let runtime_source = instrukt_core::publication::ReleaseDocsSource::from_entries(
        instrukt_platform_docs::files()
            .iter()
            .map(|(path, bytes)| (path.as_str(), *bytes)),
        instrukt_core::BUILD_VERSION,
        instrukt_core::BUILD_SOURCE_COMMIT,
    )
    .unwrap();
    assert_eq!(
        instrukt_platform_docs::INVENTORY_DIGEST,
        runtime_source.inventory_digest()
    );
    let runtime_positions: Vec<&str> = runtime_source
        .positions()
        .iter()
        .map(|d| d.as_str())
        .collect();
    assert_eq!(instrukt_platform_docs::positions(), runtime_positions);
    let runtime_host_positions: Vec<&str> = runtime_source
        .host_positions()
        .iter()
        .map(|d| d.as_str())
        .collect();
    assert_eq!(
        instrukt_platform_docs::host_positions(),
        runtime_host_positions
    );
}

#[test]
fn non_system_checkout_sync_rerenders_global_agent_files_when_release_owns_system() {
    let env = TestEnv::new();
    disable_history(&env).unwrap();
    let _t3 = crate::fixtures::t3::FakeT3::create(&env);
    crate::common::t3_readiness::configure(
        &env,
        vec![crate::common::t3_readiness::provider(
            "claude",
            "claudeAgent",
            true,
        )],
        serde_json::json!({}),
    );

    env.run(env.home(), ["install"]).success();
    let claude_md = env.home().join(".claude/CLAUDE.md");
    let before = std::fs::read_to_string(&claude_md).unwrap();
    assert!(before.contains("instrukt docs get --domain sdlc"));
    assert!(!before.contains("customops"));

    // A repository owning only a custom domain syncs while `instrukt-release`
    // owns `system`; global agent files re-render to include the new domain.
    let repo = env.git_repo("customops-repo");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: customops-repo\nmodules: {{todos: false}}\n"
        ),
    );
    repo.write(
        "docs/domain/customops/index.yaml",
        "description: Custom operations rules.\ncompression: off\nexpanded:\n  - customops/policy/rule\n",
    );
    repo.write("docs/domain/customops/policy/rule.md", &policy("Rule"));
    repo.commit("add customops domain");

    // `instrukt init` previews the global agent files that `instrukt sync` will
    // re-render because `instrukt-release` owns `system`.
    let init = env.run(repo.path(), ["init"]).success();
    let init_out = String::from_utf8_lossy(&init.get_output().stdout);
    assert!(
        !init_out.contains("not written; the repository holds no docs/system/"),
        "expected init claims preview to reflect release-owned system global rendering, got:\n{init_out}"
    );
    assert!(
        init_out.contains("global agent file of claude")
            && init_out.contains(&claude_md.display().to_string()),
        "expected init claims preview to list CLAUDE.md, got:\n{init_out}"
    );

    env.run(repo.path(), ["sync"]).success();
    let after = std::fs::read_to_string(&claude_md).unwrap();
    assert!(
        after.contains("instrukt docs get --domain customops"),
        "expected global CLAUDE.md to re-render with customops when release owns system, got:\n{after}"
    );
}

#[test]
fn repeat_install_renders_newly_enabled_runtime_and_repairs_drifted_global_files() {
    let env = TestEnv::new();
    disable_history(&env).unwrap();
    let _t3 = crate::fixtures::t3::FakeT3::create(&env);
    crate::common::t3_readiness::configure(
        &env,
        vec![crate::common::t3_readiness::provider(
            "claude",
            "claudeAgent",
            true,
        )],
        serde_json::json!({}),
    );

    env.run(env.home(), ["install"]).success();
    let claude_md = env.home().join(".claude/CLAUDE.md");
    let codex_md = env.home().join(".codex/AGENTS.md");
    let original_claude = std::fs::read_to_string(&claude_md).unwrap();
    assert!(original_claude.contains("instrukt docs get --domain sdlc"));
    assert!(!codex_md.exists());

    // Enabling a second runtime (`codex`) causes the next `instrukt install` to
    // render its global agent file even though the binary's platform docs are unchanged.
    crate::common::t3_readiness::configure(
        &env,
        vec![
            crate::common::t3_readiness::provider("claude", "claudeAgent", true),
            crate::common::t3_readiness::provider("codex", "codex", true),
        ],
        serde_json::json!({}),
    );
    let added = env.run(env.home(), ["install", "--json"]).success();
    let added_json: Value = serde_json::from_slice(&added.get_output().stdout).unwrap();
    assert!(
        added_json["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "platform docs" && r["disposition"] == "installed"),
        "expected platform docs to re-render when codex is enabled, got: {added_json}"
    );
    let original_codex = std::fs::read_to_string(&codex_md).unwrap();
    assert!(original_codex.contains("instrukt docs get --domain sdlc"));

    // Unchanged repeat install reuses without rewriting.
    let reused = env.run(env.home(), ["install", "--json"]).success();
    let reused_json: Value = serde_json::from_slice(&reused.get_output().stdout).unwrap();
    assert!(
        reused_json["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "platform docs" && r["disposition"] == "reused"),
        "expected reused platform docs when runtimes and files are unchanged, got: {reused_json}"
    );

    // Modifying one global file and deleting another are both repaired by `instrukt install`.
    std::fs::write(&claude_md, "drifted\n").unwrap();
    std::fs::remove_file(&codex_md).unwrap();
    let repaired = env.run(env.home(), ["install", "--json"]).success();
    let repaired_json: Value = serde_json::from_slice(&repaired.get_output().stdout).unwrap();
    assert!(
        repaired_json["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "platform docs" && r["disposition"] == "installed"),
        "expected drifted/deleted global files to be repaired, got: {repaired_json}"
    );
    assert_eq!(
        std::fs::read_to_string(&claude_md).unwrap(),
        original_claude
    );
    assert_eq!(std::fs::read_to_string(&codex_md).unwrap(), original_codex);
}
