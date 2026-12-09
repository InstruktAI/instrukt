//! The living-workspace workflow through the real command-line boundary.

use std::fs;

use assert_cmd::assert::Assert;

use crate::common::{Snapshot, TestEnv};
use crate::fixtures::documented;

fn machine() -> TestEnv {
    let mut env = TestEnv::new();
    env.set_env("INSTRUKT_NOW", "2030-01-01T00:00:00Z");
    env
}

fn observe(env: &TestEnv, transcript: &mut String, label: &str, result: Assert) {
    let output = result.get_output();
    let text = format!(
        "{label}:\n{}{}\n",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    transcript.push_str(&text.replace(
        env.path("").to_string_lossy().trim_end_matches('/'),
        "[TMP]",
    ));
}

// spec: project/instrukt/spec/feature/workspace/living-workspaces UC-WS1
#[test]
fn an_agent_creates_or_joins_a_workspace_without_clobbering_work() -> anyhow::Result<()> {
    let env = machine();
    let mut transcript = String::new();
    observe(
        &env,
        &mut transcript,
        "Create",
        env.run(
            env.home(),
            [
                "workspace",
                "init",
                "research",
                "--global",
                "--title",
                "Research",
                "--summary",
                "Compare source implementations",
                "--tag",
                "Research",
            ],
        )
        .success(),
    );
    let folder = env.instrukt_home().join("workspaces/global/research");
    assert!(folder.join("index.md").is_file());
    let metadata = fs::read(folder.join(".meta.yaml"))?;
    fs::write(
        folder.join("index.md"),
        "# Research\n\nContinue in findings.md.\n",
    )?;
    fs::write(folder.join("findings.md"), "Native-authored findings.\n")?;
    let entry = fs::read(folder.join("index.md"))?;
    let findings = fs::read(folder.join("findings.md"))?;
    observe(
        &env,
        &mut transcript,
        "Join",
        env.run(env.home(), ["workspace", "init", "research", "--global"])
            .success(),
    );
    assert_eq!(fs::read(folder.join(".meta.yaml"))?, metadata);
    assert_eq!(fs::read(folder.join("index.md"))?, entry);
    assert_eq!(fs::read(folder.join("findings.md"))?, findings);
    observe(
        &env,
        &mut transcript,
        "Missing creation metadata",
        env.run(env.home(), ["workspace", "init", "missing", "--global"])
            .failure(),
    );
    assert!(
        !env.instrukt_home()
            .join("workspaces/global/missing")
            .exists()
    );
    insta::assert_snapshot!("create-and-join", transcript);
    Ok(())
}

// spec: project/instrukt/spec/feature/workspace/living-workspaces UC-WS2
#[test]
fn an_agent_updates_and_archives_a_workspace_at_its_existing_address() -> anyhow::Result<()> {
    let mut env = machine();
    env.run(
        env.home(),
        [
            "workspace",
            "init",
            "design",
            "--global",
            "--title",
            "Design",
            "--summary",
            "Initial design",
        ],
    )
    .success();
    let folder = env.instrukt_home().join("workspaces/global/design");
    fs::write(folder.join("index.md"), "# Design\n\nSee decision.md.\n")?;
    fs::write(folder.join("decision.md"), "An evolving decision.\n")?;
    let entry = fs::read(folder.join("index.md"))?;
    let decision = fs::read(folder.join("decision.md"))?;
    env.set_env("INSTRUKT_NOW", "2030-01-02T00:00:00Z");
    let mut transcript = String::new();
    observe(
        &env,
        &mut transcript,
        "Update",
        env.run(
            env.home(),
            [
                "workspace",
                "update",
                "design",
                "--global",
                "--summary",
                "Compared the implementations",
                "--tag",
                "  Deep__Research  ",
                "--tag",
                "deep-research",
                "--repo",
                "code.example/team/source",
            ],
        )
        .success(),
    );
    assert_eq!(fs::read(folder.join("index.md"))?, entry);
    assert_eq!(fs::read(folder.join("decision.md"))?, decision);
    env.set_env("INSTRUKT_NOW", "2030-01-03T00:00:00Z");
    observe(
        &env,
        &mut transcript,
        "Archive",
        env.run(
            env.home(),
            [
                "workspace",
                "update",
                "design",
                "--global",
                "--status",
                "archived",
            ],
        )
        .success(),
    );
    assert!(folder.is_dir());
    assert_eq!(fs::read(folder.join("index.md"))?, entry);
    assert_eq!(fs::read(folder.join("decision.md"))?, decision);
    observe(
        &env,
        &mut transcript,
        "Active listing",
        env.run(env.home(), ["workspace", "list", "--global"])
            .success(),
    );
    observe(
        &env,
        &mut transcript,
        "Archived listing",
        env.run(
            env.home(),
            ["workspace", "list", "--global", "--status", "archived"],
        )
        .success(),
    );
    observe(
        &env,
        &mut transcript,
        "Inspect archived",
        env.run(env.home(), ["workspace", "show", "design", "--global"])
            .success(),
    );
    insta::assert_snapshot!("update-and-archive", transcript);
    Ok(())
}

// spec: project/instrukt/spec/feature/workspace/living-workspaces UC-WS3
#[test]
fn an_agent_discovers_and_inspects_exactly_one_workspace_scope() -> anyhow::Result<()> {
    let env = machine();
    let alpha = documented::project(&env, "alpha", &[]);
    let beta = documented::project(&env, "beta", &[]);
    env.run(
        alpha.path(),
        [
            "workspace",
            "init",
            "design",
            "--title",
            "Alpha design",
            "--summary",
            "Alpha research",
            "--tag",
            "research",
            "--repo",
            "code.example/team/source",
        ],
    )
    .success();
    env.run(
        alpha.path(),
        [
            "workspace",
            "init",
            "handoff",
            "--title",
            "Alpha handoff",
            "--summary",
            "Continue the design",
            "--tag",
            "research",
        ],
    )
    .success();
    env.run(
        beta.path(),
        [
            "workspace",
            "init",
            "comparison",
            "--title",
            "Beta comparison",
            "--summary",
            "Beta research",
            "--tag",
            "beta",
        ],
    )
    .success();
    env.run(
        env.home(),
        [
            "workspace",
            "init",
            "platform",
            "--global",
            "--title",
            "Platform",
            "--summary",
            "Cross-project research",
            "--tag",
            "platform",
        ],
    )
    .success();
    let upstream = env.git_repo("upstream");
    upstream
        .write("source.rs", "fn main() {}\n")
        .commit("add source");
    let cache = env
        .instrukt_home()
        .join("cache/git/code.example/team/source");
    fs::create_dir_all(
        cache
            .parent()
            .ok_or_else(|| anyhow::anyhow!("cache has no parent"))?,
    )?;
    env.git(
        env.home(),
        [
            "clone",
            upstream
                .path()
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("upstream path is not UTF-8"))?,
            cache
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("cache path is not UTF-8"))?,
        ],
    );
    // Inspection must leave pending owned-file conversion pending.
    fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        "schema_version: 16\nrunner: {runtime: t3}\n",
    )?;
    let before = Snapshot::over(
        vec![
            alpha.path().join("instrukt.yaml"),
            beta.path().join("instrukt.yaml"),
        ],
        vec![env.instrukt_home(), env.log_dir(), env.home().join(".t3")],
    );
    let mut transcript = String::new();
    observe(
        &env,
        &mut transcript,
        "Implicit project",
        env.run(alpha.path(), ["workspace", "list"]).success(),
    );
    observe(
        &env,
        &mut transcript,
        "Global",
        env.run(alpha.path(), ["workspace", "list", "--global"])
            .success(),
    );
    observe(
        &env,
        &mut transcript,
        "Explicit project",
        env.run(env.home(), ["workspace", "list", "--project", "beta"])
            .success(),
    );
    observe(
        &env,
        &mut transcript,
        "Tag filter",
        env.run(alpha.path(), ["workspace", "list", "--tag", "research"])
            .success(),
    );
    observe(
        &env,
        &mut transcript,
        "Repository filter and JSON",
        env.run(
            alpha.path(),
            [
                "workspace",
                "list",
                "--repo",
                "code.example/team/source",
                "--json",
            ],
        )
        .success(),
    );
    observe(
        &env,
        &mut transcript,
        "Inspect",
        env.run(alpha.path(), ["workspace", "show", "design"])
            .success(),
    );
    observe(
        &env,
        &mut transcript,
        "Conflicting scope",
        env.run(
            alpha.path(),
            ["workspace", "list", "--global", "--project", "beta"],
        )
        .failure(),
    );
    observe(
        &env,
        &mut transcript,
        "Missing explicit scope",
        env.run(env.home(), ["workspace", "list"]).failure(),
    );
    assert!(
        before
            .changed_excluding_activity(&env.instrukt_home())
            .is_empty(),
        "inspection changed {:?}",
        before.changed_excluding_activity(&env.instrukt_home())
    );
    insta::assert_snapshot!("scoped-discovery", transcript);
    Ok(())
}

// spec: project/instrukt/spec/feature/workspace/living-workspaces UC-WS4
#[test]
fn an_agent_removes_and_restores_a_workspace_within_its_recovery_window() -> anyhow::Result<()> {
    let env = machine();
    env.run(
        env.home(),
        [
            "workspace",
            "init",
            "research",
            "--global",
            "--title",
            "Research",
            "--summary",
            "Global research",
        ],
    )
    .success();
    env.run(
        env.home(),
        [
            "workspace",
            "init",
            "sibling",
            "--global",
            "--title",
            "Sibling",
            "--summary",
            "Other global work",
        ],
    )
    .success();
    env.run(
        env.home(),
        [
            "workspace",
            "init",
            "research",
            "--project",
            "alpha",
            "--title",
            "Project research",
            "--summary",
            "Project work",
        ],
    )
    .success();
    let folder = env.instrukt_home().join("workspaces/global/research");
    fs::write(folder.join("notes.md"), "Authored findings to recover.\n")?;
    let metadata = fs::read(folder.join(".meta.yaml"))?;
    let notes = fs::read(folder.join("notes.md"))?;
    let siblings = Snapshot::over(
        Vec::new(),
        vec![
            env.instrukt_home().join("workspaces/global/sibling"),
            env.instrukt_home()
                .join("workspaces/project/alpha/research"),
        ],
    );
    let mut transcript = String::new();
    observe(
        &env,
        &mut transcript,
        "Remove",
        env.run(env.home(), ["workspace", "rm", "research", "--global"])
            .success(),
    );
    assert!(!folder.exists());
    let retained = env
        .instrukt_home()
        .join("workspaces/.removed/global/research/content");
    assert_eq!(fs::read(retained.join("notes.md"))?, notes);
    observe(
        &env,
        &mut transcript,
        "List after removal",
        env.run(env.home(), ["workspace", "list", "--global"])
            .success(),
    );
    observe(
        &env,
        &mut transcript,
        "Inspect removed",
        env.run(env.home(), ["workspace", "show", "research", "--global"])
            .failure(),
    );
    observe(
        &env,
        &mut transcript,
        "Restore",
        env.run(env.home(), ["workspace", "restore", "research", "--global"])
            .success(),
    );
    assert_eq!(fs::read(folder.join(".meta.yaml"))?, metadata);
    assert_eq!(fs::read(folder.join("notes.md"))?, notes);
    env.run(env.home(), ["workspace", "rm", "research", "--global"])
        .success();
    env.run(
        env.home(),
        [
            "workspace",
            "init",
            "research",
            "--global",
            "--title",
            "New research",
            "--summary",
            "New live work",
        ],
    )
    .success();
    let occupied = Snapshot::over(Vec::new(), vec![folder.clone(), retained.clone()]);
    observe(
        &env,
        &mut transcript,
        "Occupied restore",
        env.run(env.home(), ["workspace", "restore", "research", "--global"])
            .failure(),
    );
    observe(
        &env,
        &mut transcript,
        "Missing removal restore",
        env.run(env.home(), ["workspace", "restore", "missing", "--global"])
            .failure(),
    );
    observe(
        &env,
        &mut transcript,
        "Missing workspace removal",
        env.run(env.home(), ["workspace", "rm", "missing", "--global"])
            .failure(),
    );
    assert!(occupied.changed().is_empty());
    assert!(siblings.changed().is_empty());
    insta::assert_snapshot!("remove-and-restore", transcript);
    Ok(())
}

// spec: project/instrukt/spec/feature/workspace/living-workspaces UC-WS5
#[test]
fn an_agent_continues_a_workspace_from_recorded_extractions_and_repo_reads() -> anyhow::Result<()> {
    let mut env = machine();
    env.run(
        env.home(),
        [
            "workspace",
            "init",
            "research",
            "--global",
            "--title",
            "Research",
            "--summary",
            "Track extractions and external reads",
        ],
    )
    .success();
    let folder = env.instrukt_home().join("workspaces/global/research");
    fs::write(folder.join("index.md"), "# Research\n\nFirst draft.\n")?;
    let rev = "0123456789abcdef0123456789abcdef01234567";

    env.set_env("INSTRUKT_NOW", "2030-01-02T00:00:00Z");
    env.run(
        env.home(),
        [
            "workspace",
            "record",
            "research",
            "--global",
            "--note",
            "index.md",
            "--produced",
            "sdlc/policy/testing",
        ],
    )
    .success();

    env.set_env("INSTRUKT_NOW", "2030-01-03T00:00:00Z");
    env.run(
        env.home(),
        [
            "workspace",
            "record",
            "research",
            "--global",
            "--repo",
            "code.example/team/source",
            "--revision",
            rev,
        ],
    )
    .success();

    // Revise the entry document after extraction.
    fs::write(folder.join("index.md"), "# Research\n\nRevised draft.\n")?;
    let before = Snapshot::over(Vec::new(), vec![folder.clone()]);

    let show_changed = env
        .run(env.home(), ["workspace", "show", "research", "--global"])
        .success();
    let changed_out = String::from_utf8_lossy(&show_changed.get_output().stdout);
    assert!(
        changed_out.contains("sdlc/policy/testing")
            && changed_out.contains("changed since extraction"),
        "expected extraction listed with snippet and changed status:\n{changed_out}"
    );
    assert!(
        changed_out.contains("code.example/team/source") && changed_out.contains(rev),
        "expected repository read listed with revision:\n{changed_out}"
    );
    assert!(
        before.changed().is_empty(),
        "show must not alter workspace files or record: {:?}",
        before.changed()
    );

    env.set_env("INSTRUKT_NOW", "2030-01-04T00:00:00Z");
    env.run(
        env.home(),
        [
            "workspace",
            "record",
            "research",
            "--global",
            "--note",
            "index.md",
            "--produced",
            "sdlc/policy/code-quality",
        ],
    )
    .success();

    let show_updated = env
        .run(env.home(), ["workspace", "show", "research", "--global"])
        .success();
    let updated_out = String::from_utf8_lossy(&show_updated.get_output().stdout);
    assert!(
        updated_out.contains("sdlc/policy/testing")
            && updated_out.contains("changed since extraction"),
        "expected prior extraction to remain listed and changed:\n{updated_out}"
    );
    assert!(
        updated_out.contains("sdlc/policy/code-quality") && updated_out.contains("unchanged"),
        "expected new extraction to be listed and reported unchanged:\n{updated_out}"
    );

    let list_json = env
        .run(env.home(), ["workspace", "list", "--global", "--json"])
        .success();
    let parsed: serde_json::Value = serde_json::from_slice(&list_json.get_output().stdout)?;
    let sources = parsed["workspaces"][0]["metadata"]["sources"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("list --json missing metadata.sources"))?;
    assert_eq!(sources.len(), 3);
    Ok(())
}
