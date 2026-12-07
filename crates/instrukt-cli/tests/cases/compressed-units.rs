//! Compressed units: the inspection, and the renderings that hold units
//! (`docs/project/spec/feature/publication/compressed-units.md`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use std::os::unix::fs::PermissionsExt;

use crate::common;
use common::{Repo, TestEnv};
use sha2::{Digest, Sha256};

const LAYER: &str = "schema_version: 6\nproject: demo\n";

/// A general policy titled `title` whose one rule is `rule`.
fn policy(title: &str, rule: &str) -> String {
    format!(
        "---\ndescription: About {title}.\n---\n\n# {title} — Policy\n\n## Rules\n\n{rule}\n\n## Rationale\n\n{title}: why.\n\n## Scope\n\nAll.\n\n## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n"
    )
}

/// The SHA-256, in hex, of `text`'s body after its frontmatter: the prose
/// a unit of it is written from.
fn prose_digest(text: &str) -> String {
    let body = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map_or(text, |(_, body)| body);
    hex::encode(Sha256::digest(body.as_bytes()))
}

/// A unit declaring `digest`.
fn unit(digest: &str, body: &str) -> String {
    format!("---\nsource_sha256: {digest}\nmodel: test-model\n---\n{body}")
}

/// Every file below `dir` outside `.git`, with its bytes.
fn files_below(dir: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_entry(|e| e.file_name() != ".git")
        .map(Result::unwrap)
        .filter(|e| e.file_type().is_file())
        .map(|e| {
            (
                e.path().strip_prefix(dir).unwrap().to_path_buf(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

/// `instrukt docs units` with `args` in `repo`, with its exit status and
/// standard output.
fn units(env: &TestEnv, repo: &Repo, args: &[&str]) -> (Option<i32>, String) {
    let mut all = vec!["docs", "units"];
    all.extend_from_slice(args);
    let output = env.instrukt(repo.path()).args(all).output().unwrap();
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

/// `instrukt docs budget` with `args` in `repo`, with its exit status and
/// standard output.
fn budget(env: &TestEnv, repo: &Repo, args: &[&str]) -> (Option<i32>, String) {
    let mut all = vec!["docs", "budget"];
    all.extend_from_slice(args);
    let output = env.instrukt(repo.path()).args(all).output().unwrap();
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

// spec: project/instrukt/spec/feature/publication/compressed-units UC-CU3
#[test]
fn a_pipeline_learns_offline_exactly_which_units_to_write() {
    let mut env = TestEnv::new();
    let home = env.path("no-home");
    let logs = env.path("no-logs");
    env.set_env("INSTRUKT_HOME", home.to_str().unwrap())
        .set_env("INSTRUKT_LOG_DIR", logs.to_str().unwrap());
    let origin = env.git_repo("origin");
    let old_alpha = policy("Alpha", "Do alpha.");
    let alpha = policy("Alpha", "Do alpha, and say so.");
    let beta = policy("Beta", "Do beta.");
    let gone = policy("Gone", "Do what is gone.");
    origin
        .write("instrukt.yaml", LAYER)
        .write(
            "docs/general/index.yaml",
            "expanded:\n  - general/policy/alpha\n  - general/policy/beta\n",
        )
        .write("docs/general/policy/alpha.md", &alpha)
        .write("docs/general/policy/beta.md", &beta)
        .write(
            "docs/_compressed/general/policy/alpha.md",
            &unit(&prose_digest(&old_alpha), "- do alpha\n"),
        )
        .write(
            "docs/_compressed/general/policy/gone.md",
            &unit(&prose_digest(&gone), "- do what is gone\n"),
        );
    origin.commit("documentation");
    let clone = env.clone_repo(origin.path(), "clone");
    let before = files_below(clone.path());

    let (code, text) = units(&env, &clone, &[]);
    assert_eq!(code, Some(3));
    insta::assert_snapshot!("units_name_the_work", text);
    let (code, json) = units(&env, &clone, &["--json"]);
    assert_eq!(code, Some(3));
    insta::assert_snapshot!("units_name_the_work_as_json", json);
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    let digests = |list: &str| -> Vec<(String, String, String)> {
        report[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["source"].as_str().unwrap().to_owned(),
                    item["unit"].as_str().unwrap().to_owned(),
                    item["source_sha256"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let stale = digests("stale");
    let missing = digests("missing");
    // Each renewed unit declares the digest of the prose this test wrote.
    let declared = |work: &[(String, String, String)]| -> Vec<String> {
        work.iter().map(|(_, _, digest)| digest.clone()).collect()
    };
    assert_eq!(declared(&stale), [prose_digest(&alpha)]);
    assert_eq!(declared(&missing), [prose_digest(&beta)]);
    assert!(!home.exists(), "the inspection created a home");
    assert!(!logs.exists(), "the inspection wrote a log");
    assert_eq!(files_below(clone.path()), before, "the inspection wrote");

    // Every inlined source gets a current unit at the place named, with the
    // digest named, and the orphan is removed.
    for (_, place, digest) in stale.iter().chain(&missing) {
        clone.write(place, &unit(digest, "- the rule; its reason\n"));
    }
    std::fs::remove_file(clone.path().join("docs/_compressed/general/policy/gone.md")).unwrap();
    let (code, text) = units(&env, &clone, &[]);
    assert_eq!(code, Some(0));
    insta::assert_snapshot!("units_find_nothing_to_compress", text);
}

// spec: project/instrukt/spec/feature/publication/compressed-units UC-CU4
#[test]
fn a_maintainer_controls_each_position_scope_offline() {
    let mut env = TestEnv::new();
    let home = env.path("no-home");
    let logs = env.path("no-logs");
    env.set_env("INSTRUKT_HOME", home.to_str().unwrap())
        .set_env("INSTRUKT_LOG_DIR", logs.to_str().unwrap());
    let origin = env.git_repo("origin");
    let alpha = requiring(
        &policy("Alpha", "Do alpha."),
        "acme/policy/beta\n- general/policy/foreign",
    );
    let beta = policy("Beta", "Do beta, and say so.");
    let old_beta = policy("Beta", "Do beta.");
    let domain_index =
        "description: Acme.\nexpanded: [acme/policy/alpha]\nlisted: [acme/policy/listed]\n";
    origin
        .write(
            "docs/general/index.yaml",
            "compression: baseline\nexpanded: [general/policy/core]\n",
        )
        .write("docs/general/policy/core.md", &policy("Core", "Do core."))
        .write(
            "docs/general/policy/foreign.md",
            &requiring(&policy("Foreign", "Do foreign."), "acme/policy/other"),
        )
        .write(
            "docs/domain/acme/index.yaml",
            &format!("compression: baseline\n{domain_index}"),
        )
        .write("docs/domain/acme/policy/alpha.md", &alpha)
        .write("docs/domain/acme/policy/beta.md", &beta)
        .write(
            "docs/domain/acme/policy/listed.md",
            &policy("Listed", "Do listed."),
        )
        .write(
            "docs/domain/acme/policy/other.md",
            &policy("Other", "Do other."),
        )
        .write(
            "docs/domain/acme/policy/pending.md",
            &policy("Pending", "Do pending.").replacen(
                "---\n",
                "---\ndelivered_by: [future-work]\n",
                1,
            ),
        )
        .write(
            "docs/domain/unindexed/policy/alone.md",
            &policy("Alone", "Do alone."),
        )
        .write(
            "docs/_compressed/domain/acme/policy/beta.md",
            &unit(&prose_digest(&old_beta), "- do beta\n"),
        )
        .write(
            "docs/_compressed/domain/acme/policy/broken.md",
            "not a unit\n",
        );
    origin.commit("positions without workspace configuration");
    let repo = env.clone_repo(origin.path(), "clone");
    let before = files_below(repo.path());
    let (code, baseline) = units(&env, &repo, &["--json"]);
    assert_eq!(code, Some(1));
    let report: serde_json::Value = serde_json::from_str(&baseline).unwrap();
    assert_eq!(report["missing"].as_array().unwrap().len(), 2);
    assert_eq!(report["stale"].as_array().unwrap().len(), 1);
    assert_eq!(report["findings"].as_array().unwrap().len(), 1);
    assert_eq!(files_below(repo.path()), before);

    std::fs::remove_file(
        repo.path()
            .join("docs/_compressed/domain/acme/policy/broken.md"),
    )
    .unwrap();
    repo.write(
        "docs/domain/acme/index.yaml",
        &format!("compression: listed\n{domain_index}"),
    );
    let (code, listed) = units(&env, &repo, &["--json"]);
    assert_eq!(code, Some(3));
    let report: serde_json::Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(report["missing"].as_array().unwrap().len(), 3);

    repo.write(
        "docs/domain/acme/index.yaml",
        &format!("compression: everything\n{domain_index}"),
    );
    let (code, everything) = units(&env, &repo, &["--json"]);
    assert_eq!(code, Some(3));
    let report: serde_json::Value = serde_json::from_str(&everything).unwrap();
    assert_eq!(report["missing"].as_array().unwrap().len(), 4);

    repo.write(
        "docs/domain/acme/index.yaml",
        &format!("compression: off\n{domain_index}"),
    );
    let (code, off) = units(&env, &repo, &["--json"]);
    assert_eq!(code, Some(3));
    let report: serde_json::Value = serde_json::from_str(&off).unwrap();
    assert_eq!(report["missing"].as_array().unwrap().len(), 1);
    assert_eq!(report["orphaned"].as_array().unwrap().len(), 1);
    assert!(!home.exists());
    assert!(!logs.exists());
    insta::assert_snapshot!(
        "position_scope",
        format!("BASELINE\n{baseline}\nLISTED\n{listed}\nEVERYTHING\n{everything}\nOFF\n{off}")
    );
}

// spec: project/instrukt/spec/feature/publication/compressed-units UC-CU6
#[test]
fn a_developer_reads_domain_units_with_fallback_and_opt_out() {
    let env = TestEnv::new();
    let repo = env.git_repo("demo");
    let alpha = requiring(&policy("Alpha", "Do alpha."), "acme/policy/beta");
    let beta = policy("Beta", "Do beta.");
    repo.write("instrukt.yaml", LAYER)
        .write(
            "docs/domain/acme/index.yaml",
            "description: Acme.\ncompression: baseline\nexpanded: [acme/policy/alpha]\n",
        )
        .write("docs/domain/acme/policy/alpha.md", &alpha)
        .write("docs/domain/acme/policy/beta.md", &beta)
        .write(
            "docs/_compressed/domain/acme/policy/alpha.md",
            &unit(&prose_digest(&alpha), "- MUST do alpha\n"),
        )
        .write(
            "docs/_compressed/domain/acme/policy/beta.md",
            &unit(&prose_digest(&beta), "- MUST do beta\n"),
        );
    repo.commit("domain baseline");
    env.run(repo.path(), ["sync"]).success();
    let compressed = env
        .run(repo.path(), ["docs", "get", "--domain", "acme"])
        .success();
    let compressed = shown(
        &env,
        &String::from_utf8_lossy(&compressed.get_output().stdout),
    );

    // Damage one published home unit on disk: that source degrades to prose
    // with a warning while the other baseline source stays compressed.
    let home_beta_unit = env
        .instrukt_home()
        .join("docs/acme/_compressed/policy/beta.md");
    std::fs::write(&home_beta_unit, "unreadable unit\n").unwrap();
    let degraded = env
        .run(repo.path(), ["docs", "get", "--domain", "acme"])
        .success();
    let degraded = shown(
        &env,
        &String::from_utf8_lossy(&degraded.get_output().stdout),
    );

    // Turn compression off, remove the now-orphaned units, and republish.
    repo.write(
        "docs/domain/acme/index.yaml",
        "description: Acme.\ncompression: off\nexpanded: [acme/policy/alpha]\n",
    );
    std::fs::remove_file(
        repo.path()
            .join("docs/_compressed/domain/acme/policy/alpha.md"),
    )
    .unwrap();
    std::fs::remove_file(
        repo.path()
            .join("docs/_compressed/domain/acme/policy/beta.md"),
    )
    .unwrap();
    repo.commit("disable domain compression");
    env.run(repo.path(), ["sync"]).success();
    let prose = env
        .run(repo.path(), ["docs", "get", "--domain", "acme"])
        .success();
    let prose = shown(&env, &String::from_utf8_lossy(&prose.get_output().stdout));
    insta::assert_snapshot!(
        "domain_baseline",
        format!("COMPRESSED\n{compressed}\nDEGRADED\n{degraded}\nOFF\n{prose}")
    );
}

// spec: project/instrukt/spec/feature/publication/compressed-units UC-CU5
#[test]
fn maintainer_checks_runtime_budget_after_lossless_units_are_committed() {
    let mut env = TestEnv::new();
    let home = env.path("no-home");
    let logs = env.path("no-logs");
    env.set_env("INSTRUKT_HOME", home.to_str().unwrap())
        .set_env("INSTRUKT_LOG_DIR", logs.to_str().unwrap());
    let origin = env.git_repo("origin");
    let care = policy("Care", "Take care.\n\n<!-- @config: modules.todos -->");
    origin
        .write(
            "docs/general/index.yaml",
            "expanded: [general/policy/care]\n",
        )
        .write("docs/general/policy/care.md", &care)
        .write(
            "docs/_compressed/general/policy/care.md",
            &unit(
                &prose_digest(&care),
                "- MUST care\n\n<!-- @config: modules.todos -->\n",
            ),
        )
        .write("docs/domain/acme/index.yaml", "description: Acme.\n")
        .write(
            "docs/domain/acme/policy/rules.md",
            &policy("Rules", "Do the work."),
        );
    origin.commit("lossless units without workspace configuration");
    let repo = env.clone_repo(origin.path(), "clone");
    let inspect = |repo: &Repo| {
        let before = (files_below(repo.path()), home.exists(), logs.exists());
        let output = env
            .instrukt(repo.path())
            .args(["docs", "budget", "--json"])
            .output()
            .unwrap();
        assert_eq!(
            (files_below(repo.path()), home.exists(), logs.exists()),
            before
        );
        (
            output.status.code(),
            String::from_utf8(output.stdout).unwrap(),
        )
    };
    let (code, fit) = inspect(&repo);
    assert_eq!(code, Some(0));
    let report: serde_json::Value = serde_json::from_str(&fit).unwrap();
    assert_eq!(report["entrypoints"].as_array().unwrap().len(), 2);
    let codex_fit = entrypoint(&report, "codex");
    assert_eq!(codex_fit["cap"].as_u64(), Some(32_768));
    assert_eq!(codex_fit["over_budget"].as_bool(), Some(false));
    let antigravity_fit = entrypoint(&report, "antigravity");
    assert_eq!(antigravity_fit["cap"].as_u64(), Some(24_000));
    assert_eq!(antigravity_fit["over_budget"].as_bool(), Some(false));
    assert!(report["findings"].as_array().unwrap().is_empty());

    let large = policy("Large", &"Apply the rule.\n".repeat(2500));
    let company_policy = policy("Company", "Use company knowledge.");
    repo.write("docs/domain/company-base/index.yaml", "skill: [false]\n")
        .write("docs/domain/company-base/policy/rules.md", &company_policy)
        .write(
            "docs/_compressed/domain/company-base/policy/rules.md",
            "not a unit\n",
        );
    let (company_code, company_fit) = inspect(&repo);
    assert_eq!(company_code, code);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&company_fit).unwrap(),
        report
    );

    repo.write(
        "docs/general/index.yaml",
        "expanded: [general/policy/care, general/policy/large]\n",
    )
    .write("docs/general/policy/large.md", &large)
    .write(
        "docs/_compressed/general/policy/large.md",
        &unit(
            &prose_digest(&large),
            &"- MUST apply the rule\n".repeat(1500),
        ),
    );
    repo.commit("grow the selection with current committed units");
    let (code, _) = units(&env, &repo, &["--json"]);
    assert_eq!(code, Some(0));
    env.run(repo.path(), ["docs", "render", "--check"])
        .success();
    let (code, over) = inspect(&repo);
    assert_eq!(code, Some(1));
    let report: serde_json::Value = serde_json::from_str(&over).unwrap();
    assert_eq!(
        entrypoint(&report, "codex")["over_budget"].as_bool(),
        Some(true)
    );
    assert_eq!(
        entrypoint(&report, "antigravity")["over_budget"].as_bool(),
        Some(true)
    );
    assert!(report["findings"].as_array().unwrap().is_empty());

    repo.write("docs/_compressed/general/policy/large.md", "not a unit\n");
    let (code, finding) = inspect(&repo);
    assert_eq!(code, Some(1));
    let report: serde_json::Value = serde_json::from_str(&finding).unwrap();
    assert!(report["entrypoints"].as_array().unwrap().is_empty());
    assert_eq!(report["findings"].as_array().unwrap().len(), 2);

    let domain = env.git_repo("domain-only");
    domain
        .write("docs/domain/acme/index.yaml", "description: Acme.\n")
        .write(
            "docs/domain/acme/policy/rules.md",
            &policy("Rules", "Do the work."),
        );
    let (code, none) = inspect(&domain);
    assert_eq!(code, Some(0));
    let report: serde_json::Value = serde_json::from_str(&none).unwrap();
    assert!(report["entrypoints"].as_array().unwrap().is_empty());
    assert!(report["findings"].as_array().unwrap().is_empty());
    assert!(!home.exists());
    assert!(!logs.exists());

    // Fail-closed sync enforcement of `max_bytes` while preserving the last
    // valid published global agent files untouched.
    let live = TestEnv::new();
    let codex_home = live.path("codex-home");
    std::fs::create_dir_all(&codex_home).unwrap();
    claude_and_codex(&live, &codex_home);
    let platform = live.git_repo("platform");
    let small_care = policy("Care", "Take care.");
    platform
        .write("instrukt.yaml", "schema_version: 6\nproject: platform\n")
        .write(
            "docs/general/index.yaml",
            "expanded: [general/policy/care]\n",
        )
        .write("docs/general/policy/care.md", &small_care)
        .write(
            "docs/_compressed/general/policy/care.md",
            &unit(&prose_digest(&small_care), "- MUST care\n"),
        );
    platform.commit("within budget");
    live.run(platform.path(), ["sync"]).success();
    let claude_path = live.home().join(".claude/CLAUDE.md");
    let valid_claude = std::fs::read(&claude_path).unwrap();
    let valid_index = std::fs::read(live.instrukt_home().join("docs/general/index.yaml")).unwrap();

    platform
        .write(
            "docs/general/index.yaml",
            "expanded: [general/policy/care, general/policy/large]\n",
        )
        .write("docs/general/policy/large.md", &large)
        .write(
            "docs/_compressed/general/policy/large.md",
            &unit(
                &prose_digest(&large),
                &"- MUST apply the rule\n".repeat(1500),
            ),
        );
    let over_commit = platform.commit("exceed budget with current unit");
    let refused = live.run(platform.path(), ["sync"]).failure();
    assert_eq!(
        std::fs::read(&claude_path).unwrap(),
        valid_claude,
        "valid global file must stay untouched when sync refuses an over-budget rendering"
    );
    assert_eq!(
        std::fs::read(live.instrukt_home().join("docs/general/index.yaml")).unwrap(),
        valid_index,
        "published corpus must stay untouched on budget refusal"
    );
    // Each synced global file includes the absolute `live.instrukt_home()`
    // uncompressed-copy path once (`codex.uncompressed.md` is 6 bytes shorter
    // than `antigravity.uncompressed.md`), so normalize out that host-dependent
    // path length while keeping exact path-independent byte counts under snapshot.
    let home_len = live.instrukt_home().display().to_string().len();
    let codex_sync_base_bytes = 33_678usize;
    let antigravity_sync_base_bytes = 33_684usize;
    let sync_over = format!(
        "{}{}",
        shown(
            &live,
            &String::from_utf8_lossy(&refused.get_output().stdout)
        ),
        shown(
            &live,
            &String::from_utf8_lossy(&refused.get_output().stderr)
        ),
    )
    .replace(&over_commit, "[COMMIT]")
    .replace(
        &format!("{} B", codex_sync_base_bytes + home_len),
        &format!("{codex_sync_base_bytes} B (+[HOME_LEN])"),
    )
    .replace(
        &format!("{} B", antigravity_sync_base_bytes + home_len),
        &format!("{antigravity_sync_base_bytes} B (+[HOME_LEN])"),
    );

    insta::assert_snapshot!(
        "runtime_budget",
        format!(
            "FIT\n{fit}\nOVER\n{over}\nFINDING\n{finding}\nNONE\n{none}\nSYNC_OVER\n{sync_over}"
        )
    );
}

/// Locate one runtime's entry in a `docs budget --json` report.
fn entrypoint<'a>(report: &'a serde_json::Value, runtime: &str) -> &'a serde_json::Value {
    report["entrypoints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["runtime"].as_str() == Some(runtime))
        .unwrap()
}

/// A general principle titled `title`.
fn principle(title: &str) -> String {
    format!(
        "---\ndescription: About {title}.\n---\n\n# {title} — Principle\n\n## Principle\n\n{title}: the principle.\n\n## Rationale\n\n{title}: why.\n\n## Implications\n\n{title}: what follows.\n\n## Tensions\n\n{title}: none.\n"
    )
}

/// `text` with a `Required reads` section naming `read` after its title.
fn requiring(text: &str, read: &str) -> String {
    let (head, rest) = text.split_once(" — Policy\n").unwrap();
    format!("{head} — Policy\n\n## Required reads\n\n- {read}\n{rest}")
}

/// Emitted text with the test's temporary directory shown as `[TMP]`.
fn shown(env: &TestEnv, text: &str) -> String {
    let base = env.path("").display().to_string();
    text.replace(base.trim_end_matches('/'), "[TMP]")
}

/// Each of `paths` with its text, for one snapshot.
fn files_at(env: &TestEnv, paths: &[&std::path::Path]) -> String {
    paths
        .iter()
        .map(|path| {
            format!(
                "== {}\n{}",
                shown(env, &path.display().to_string()),
                shown(env, &std::fs::read_to_string(path).unwrap())
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Configures Claude and Codex through the T3 fake, Codex in `codex_home`.
fn claude_and_codex(env: &TestEnv, codex_home: &std::path::Path) {
    crate::fixtures::t3::FakeT3::create(env);
    common::t3_readiness::configure(
        env,
        vec![
            common::t3_readiness::provider("claudeAgent", "claudeAgent", true),
            common::t3_readiness::provider("codex", "codex", true),
        ],
        serde_json::json!({"codex": {"driver":"codex","config":{"homePath":codex_home}}}),
    );
}

// spec: project/instrukt/spec/feature/publication/compressed-units UC-CU1
#[test]
fn a_developers_agents_receive_the_always_on_doctrine_compressed() {
    let env = TestEnv::new();
    let codex_home = env.path("codex-home");
    std::fs::create_dir_all(&codex_home).unwrap();
    claude_and_codex(&env, &codex_home);
    let care = requiring(&policy("Care", "Take care."), "general/principle/attention");
    let attention = principle("Attention");
    let claude = policy("Claude", "Claude: write plainly.");
    let platform = env.git_repo("platform");
    platform
        .write("instrukt.yaml", "schema_version: 6\nproject: platform\n")
        .write(
            "docs/general/index.yaml",
            "expanded:\n  - general/policy/care\nagents:\n  claudeAgent:\n    - general/policy/agents/claude\n",
        )
        .write("docs/general/policy/care.md", &care)
        .write("docs/general/principle/attention.md", &attention)
        .write("docs/general/policy/agents/claude.md", &claude)
        .write(
            "docs/_compressed/general/policy/care.md",
            &unit(&prose_digest(&care), "- MUST take care -- work lasts\n"),
        )
        .write(
            "docs/_compressed/general/principle/attention.md",
            &unit(&prose_digest(&attention), "- MUST attend -- it is the principle\n"),
        )
        .write(
            "docs/_compressed/general/policy/agents/claude.md",
            &unit(&prose_digest(&claude), "- PREFER plain words -- Claude reads them\n"),
        );
    platform.commit("general");

    env.run(platform.path(), ["sync"]).success();

    insta::assert_snapshot!(
        "global_files_holding_units",
        files_at(
            &env,
            &[
                &env.home().join(".claude/CLAUDE.md"),
                &codex_home.join("AGENTS.md")
            ]
        )
    );
}

// spec: project/instrukt/spec/feature/publication/compressed-units UC-CU2
#[test]
fn stale_missing_orphaned_or_invalid_units_refuse_publication_and_rendering() {
    let env = TestEnv::new();
    let codex_home = env.path("codex-home");
    std::fs::create_dir_all(&codex_home).unwrap();
    claude_and_codex(&env, &codex_home);

    // A foreign domain opted out (`compression: off`) renders in prose without
    // triggering a unit refusal when general expands one of its snippets.
    let foreign = env.git_repo("other");
    let foreign_rule = policy("Foreign", "Stay prose.");
    foreign
        .write("instrukt.yaml", "schema_version: 6\nproject: other\n")
        .write(
            "docs/domain/other/index.yaml",
            "description: Foreign domain.\ncompression: off\nexpanded: [other/policy/foreign]\n",
        )
        .write("docs/domain/other/policy/foreign.md", &foreign_rule);
    foreign.commit("foreign off domain");
    env.run(foreign.path(), ["sync"]).success();

    let repo = env.git_repo("demo");
    let care = policy("Care", "Take care.");
    let kind = policy("Kind", "Be kind.");
    let house = requiring(
        &requiring(&policy("House", "Keep the house."), "general/policy/care"),
        "other/policy/foreign",
    );
    repo.write("instrukt.yaml", LAYER)
        .write(
            "docs/general/index.yaml",
            "expanded:\n  - general/policy/care\n  - general/policy/kind\n",
        )
        .write("docs/general/policy/care.md", &care)
        .write("docs/general/policy/kind.md", &kind)
        .write(
            "docs/project/index.yaml",
            "expanded:\n  - project/demo/policy/house\n",
        )
        .write("docs/project/policy/house.md", &house)
        .write(
            "docs/_compressed/general/policy/care.md",
            &unit(&prose_digest(&care), "- MUST take care -- work lasts\n"),
        )
        .write(
            "docs/_compressed/general/policy/kind.md",
            &unit(&prose_digest(&kind), "- MUST be kind -- people work here\n"),
        )
        .write(
            "docs/_compressed/project/policy/house.md",
            &unit(
                &prose_digest(&house),
                "- MUST keep the house -- it holds us\n",
            ),
        );
    env.run(repo.path(), ["docs", "render"]).success();
    repo.commit("valid compressed baseline");
    env.run(repo.path(), ["sync"]).success();

    let claude = env.home().join(".claude/CLAUDE.md");
    let root = repo.path().join("AGENTS.md");
    let published_care = env.instrukt_home().join("docs/general/policy/care.md");
    let valid_claude = std::fs::read(&claude).unwrap();
    let valid_root = std::fs::read(&root).unwrap();
    let valid_published_care = std::fs::read(&published_care).unwrap();

    // 1. Stale unit refuses both sync and docs render while preserving valid files.
    let changed_care = policy("Care", "Take care, and say so.");
    let changed_house = requiring(
        &requiring(
            &policy("House", "Keep the house, always."),
            "general/policy/care",
        ),
        "other/policy/foreign",
    );
    repo.write("docs/general/policy/care.md", &changed_care)
        .write("docs/project/policy/house.md", &changed_house);
    let stale_commit = repo.commit("stale units");
    let stale_sync = env.run(repo.path(), ["sync"]).failure();
    let stale_render = env.run(repo.path(), ["docs", "render"]).failure();
    let stale_check = env
        .run(repo.path(), ["docs", "render", "--check"])
        .failure();
    assert_eq!(std::fs::read(&claude).unwrap(), valid_claude);
    assert_eq!(std::fs::read(&root).unwrap(), valid_root);
    assert_eq!(
        std::fs::read(&published_care).unwrap(),
        valid_published_care
    );

    // 2. Missing unit refuses both sync and docs render.
    std::fs::remove_file(repo.path().join("docs/_compressed/project/policy/house.md")).unwrap();
    repo.commit("missing house unit");
    env.run(repo.path(), ["sync"]).failure();
    env.run(repo.path(), ["docs", "render", "--check"])
        .failure();
    assert_eq!(std::fs::read(&claude).unwrap(), valid_claude);
    assert_eq!(std::fs::read(&root).unwrap(), valid_root);

    // 3. Orphaned unit refuses both sync and docs render.
    repo.write(
        "docs/_compressed/general/policy/care.md",
        &unit(
            &prose_digest(&changed_care),
            "- MUST take care and say so -- work lasts\n",
        ),
    )
    .write(
        "docs/_compressed/project/policy/house.md",
        &unit(
            &prose_digest(&changed_house),
            "- MUST keep the house always -- it holds us\n",
        ),
    )
    .write(
        "docs/_compressed/project/policy/orphan.md",
        &unit(&prose_digest(&kind), "- orphaned\n"),
    );
    repo.commit("orphaned project unit");
    env.run(repo.path(), ["sync"]).failure();
    env.run(repo.path(), ["docs", "render", "--check"])
        .failure();
    assert_eq!(std::fs::read(&claude).unwrap(), valid_claude);
    assert_eq!(std::fs::read(&root).unwrap(), valid_root);

    // 3b. Orphaned unit in a contributing co-located position (general) refuses
    //     docs render and sync while preserving AGENTS.md even when project units
    //     are clean.
    std::fs::remove_file(
        repo.path()
            .join("docs/_compressed/project/policy/orphan.md"),
    )
    .unwrap();
    repo.write(
        "docs/_compressed/general/policy/orphan.md",
        &unit(&prose_digest(&kind), "- general orphan\n"),
    );
    let cross_orphan_commit = repo.commit("orphaned contributing general unit");
    env.run(repo.path(), ["sync"]).failure();
    let cross_orphan_render = env.run(repo.path(), ["docs", "render"]).failure();
    env.run(repo.path(), ["docs", "render", "--check"])
        .failure();
    assert_eq!(std::fs::read(&claude).unwrap(), valid_claude);
    assert_eq!(std::fs::read(&root).unwrap(), valid_root);

    // 4. Unit carrying an @reference its source does not refuses sync before writing.
    std::fs::remove_file(
        repo.path()
            .join("docs/_compressed/general/policy/orphan.md"),
    )
    .unwrap();
    repo.write(
        "docs/_compressed/general/policy/care.md",
        &unit(
            &prose_digest(&changed_care),
            "- MUST check @docs/general/policy/kind.md\n",
        ),
    );
    let kept_ref_commit = repo.commit("unit keeping reference");
    let kept_ref_sync = env.run(repo.path(), ["sync"]).failure();
    assert_eq!(std::fs::read(&claude).unwrap(), valid_claude);
    assert_eq!(
        std::fs::read(&published_care).unwrap(),
        valid_published_care
    );

    // 5. Resolving every unit lets both sync and docs render succeed again.
    repo.write("docs/general/policy/care.md", &changed_care)
        .write(
            "docs/_compressed/general/policy/care.md",
            &unit(
                &prose_digest(&changed_care),
                "- MUST take care and say so -- work lasts\n",
            ),
        );
    env.run(repo.path(), ["docs", "render"]).success();
    repo.commit("resolve units");
    env.run(repo.path(), ["sync"]).success();
    env.run(repo.path(), ["docs", "render", "--check"])
        .success();

    let combined = |assert: &assert_cmd::assert::Assert, commit: &str| {
        format!(
            "{}{}",
            shown(&env, &String::from_utf8_lossy(&assert.get_output().stdout)),
            shown(&env, &String::from_utf8_lossy(&assert.get_output().stderr)),
        )
        .replace(commit, "[COMMIT]")
    };
    insta::assert_snapshot!(
        "fail_closed_units",
        format!(
            "STALE_SYNC\n{}\nSTALE_RENDER\n{}\nSTALE_CHECK\n{}\nCROSS_ORPHAN_RENDER\n{}\nKEPT_REF_SYNC\n{}\nRESOLVED\n{}",
            combined(&stale_sync, &stale_commit),
            combined(&stale_render, &stale_commit),
            combined(&stale_check, &stale_commit),
            combined(&cross_orphan_render, &cross_orphan_commit),
            combined(&kept_ref_sync, &kept_ref_commit),
            files_at(&env, &[&claude, &root]),
        )
    );
}

/// A company concept titled `title` that states `what`.
fn company_concept(title: &str, what: &str) -> String {
    format!(
        "---\ndescription: About {title}.\n---\n\n# {title} — Concept\n\n## What\n\n{what}\n\n## Why\n\nSo every agent works from it.\n"
    )
}

// spec: project/instrukt/spec/feature/publication/compressed-units UC-CU7
#[test]
fn an_operators_company_skill_carries_its_knowledge_compressed_under_its_own_decision() {
    let env = TestEnv::new();
    let repo = env.git_repo("acme");
    let index = |scope: &str| {
        format!(
            "compression: {scope}\nexpanded:\n  - project/company-acme/concept/frames\n  - project/company-acme/concept/wheels\n  - project/company-acme/concept/terms\n"
        )
    };
    repo.write(
        "instrukt.yaml",
        "schema_version: 6\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme Bicycles\n",
    )
    .write("company.yaml", "schema_version: 8\ncompany: acme\n")
    .write("docs/project/index.yaml", &index("baseline"))
    .write(
        "docs/project/concept/frames.md",
        &company_concept("Frames", "Frames are steel."),
    )
    .write(
        "docs/project/concept/wheels.md",
        &company_concept("Wheels", "Wheels are built by hand."),
    )
    .write(
        "docs/project/concept/terms.md",
        &company_concept("Terms", "Net thirty days."),
    );
    // The digests a renewed unit of each company source declares.
    let (_, json) = units(&env, &repo, &["--json"]);
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    let digest = |source: &str| -> String {
        report["missing"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["source"] == source)
            .unwrap()["source_sha256"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // Two current units, and one whose source has changed since it was
    // written.
    repo.write(
        "docs/_compressed/project/concept/frames.md",
        &unit(
            &digest("project/company-acme/concept/frames"),
            "- frames: steel\n",
        ),
    )
    .write(
        "docs/_compressed/project/concept/wheels.md",
        &unit(
            &digest("project/company-acme/concept/wheels"),
            "- wheels: hand-built\n",
        ),
    )
    .write(
        "docs/_compressed/project/concept/terms.md",
        &unit(
            &prose_digest(&company_concept("Terms", "Net sixty days.")),
            "- terms: net sixty\n",
        ),
    );

    // The main file holds each current unit in place of its source, pointing
    // to its full prose inside the skill; the stale source and every base
    // source in prose; the legend once, before the first unit.
    env.run(repo.path(), ["docs", "skills"]).success();
    insta::assert_snapshot!(
        "company_skill_compressed",
        repo.read("skills/acme/SKILL.md")
    );
    let prose = repo.read("skills/acme/references/project/company-acme/concept/frames.md");
    assert!(!prose.is_empty());

    // The company's index turns compression off: every base and company
    // source is held in prose, and no legend appears.
    repo.write("docs/project/index.yaml", &index("off"));
    env.run(repo.path(), ["docs", "skills"]).success();
    insta::assert_snapshot!("company_skill_in_prose", repo.read("skills/acme/SKILL.md"));
}

// spec: project/instrukt/spec/feature/publication/compressed-units UC-CU8
#[test]
fn pre_fold_todo_work_branches_pass_offline_unit_and_budget_checks_through_target_lens() {
    let mut env = TestEnv::new();
    let home = env.path("no-home");
    let logs = env.path("no-logs");
    env.set_env("INSTRUKT_HOME", home.to_str().unwrap())
        .set_env("INSTRUKT_LOG_DIR", logs.to_str().unwrap());

    let slug = "target-todo";
    let other_slug = "other-todo";
    let filler = "Apply the rule clearly.\n".repeat(1200);
    let wide = policy(
        "Wide",
        &format!(
            "{filler}<!-- planned-change:{slug} -->\nOld rule.\n<!-- change:{slug} -->\nNew rule.\n<!-- /planned-change:{slug} -->"
        ),
    );
    let wide_delivered = policy("Wide", &format!("{filler}New rule."));
    let guide_base = policy("Guide", "Follow the old guide.");
    let guide_pending = policy("Guide", "Follow the new guide.");

    let origin = env.git_repo("origin");
    origin
        .write("instrukt.yaml", LAYER)
        .write(
            "docs/general/index.yaml",
            "expanded: [general/policy/wide]\n",
        )
        .write("docs/general/policy/wide.md", &wide)
        .write(
            "docs/_compressed/general/policy/wide.md",
            &unit(&prose_digest(&wide_delivered), "- MUST apply new rule\n"),
        )
        .write(
            "docs/domain/acme/index.yaml",
            "description: Acme.\ncompression: baseline\nexpanded: [acme/policy/guide]\n",
        )
        .write("docs/domain/acme/policy/guide.md", &guide_base)
        .write(
            &format!("docs/domain/acme/policy/guide.{slug}.md"),
            &guide_pending,
        )
        .write(
            "docs/_compressed/domain/acme/policy/guide.md",
            &unit(&prose_digest(&guide_pending), "- MUST follow new guide\n"),
        )
        .write(
            "scripts/check-docs-units-and-budget.sh",
            include_str!("../../../../scripts/check-docs-units-and-budget.sh"),
        )
        .write(
            "scripts/with-runtime-homes.py",
            include_str!("../../../../scripts/with-runtime-homes.py"),
        );
    for script in [
        "scripts/check-docs-units-and-budget.sh",
        "scripts/with-runtime-homes.py",
    ] {
        std::fs::set_permissions(
            origin.path().join(script),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    origin.commit("pre-fold pending docs with target-current units");

    let repo = env.clone_repo(origin.path(), "clone");
    let before = files_below(repo.path());

    // Target-lens CLI checks succeed offline without writing anything.
    let (code, target_units) = units(&env, &repo, &["--target", slug, "--json"]);
    assert_eq!(code, Some(0));
    let report: serde_json::Value = serde_json::from_str(&target_units).unwrap();
    assert!(report["stale"].as_array().unwrap().is_empty());
    assert!(report["missing"].as_array().unwrap().is_empty());
    assert!(report["orphaned"].as_array().unwrap().is_empty());
    assert!(report["findings"].as_array().unwrap().is_empty());

    let (code, target_budget) = budget(&env, &repo, &["--target", slug, "--json"]);
    assert_eq!(code, Some(0));
    let report: serde_json::Value = serde_json::from_str(&target_budget).unwrap();
    assert_eq!(report["passed"].as_bool(), Some(true));
    assert_eq!(
        entrypoint(&report, "codex")["over_budget"].as_bool(),
        Some(false)
    );
    assert_eq!(
        entrypoint(&report, "antigravity")["over_budget"].as_bool(),
        Some(false)
    );
    assert!(report["findings"].as_array().unwrap().is_empty());
    assert!(!home.exists());
    assert!(!logs.exists());
    assert_eq!(files_below(repo.path()), before);

    // Without --target, units are stale and the wide source degrades to prose,
    // failing the runtime budget cap.
    let (code, current_units) = units(&env, &repo, &["--json"]);
    assert_eq!(code, Some(3));
    let report: serde_json::Value = serde_json::from_str(&current_units).unwrap();
    assert_eq!(report["stale"].as_array().unwrap().len(), 2);

    let (code, current_budget) = budget(&env, &repo, &["--json"]);
    assert_eq!(code, Some(1));
    let report: serde_json::Value = serde_json::from_str(&current_budget).unwrap();
    assert_eq!(report["passed"].as_bool(), Some(false));
    assert_eq!(
        entrypoint(&report, "codex")["over_budget"].as_bool(),
        Some(false)
    );
    assert_eq!(
        entrypoint(&report, "antigravity")["over_budget"].as_bool(),
        Some(true)
    );

    // With a different todo's target lens, the pending changes remain withheld
    // so units are stale and the runtime budget cap fails.
    let (code, other_units) = units(&env, &repo, &["--target", other_slug, "--json"]);
    assert_eq!(code, Some(3));
    let report: serde_json::Value = serde_json::from_str(&other_units).unwrap();
    assert_eq!(report["stale"].as_array().unwrap().len(), 2);

    let (code, other_budget) = budget(&env, &repo, &["--target", other_slug, "--json"]);
    assert_eq!(code, Some(1));
    let report: serde_json::Value = serde_json::from_str(&other_budget).unwrap();
    assert_eq!(report["passed"].as_bool(), Some(false));
    assert_eq!(
        entrypoint(&report, "codex")["over_budget"].as_bool(),
        Some(false)
    );
    assert_eq!(
        entrypoint(&report, "antigravity")["over_budget"].as_bool(),
        Some(true)
    );

    // CI script runs both checks under the target lens strictly on pull_request
    // runs for valid <slug>/work head refs, without writing anything.
    let run_script = |event: Option<&str>, head_ref: Option<&str>| -> Option<i32> {
        let mut cmd = env.command(
            &repo.path().join("scripts/check-docs-units-and-budget.sh"),
            repo.path(),
        );
        cmd.env("INSTRUKT_CHECK_BIN", env!("CARGO_BIN_EXE_instrukt"))
            .env_remove("GITHUB_EVENT_NAME")
            .env_remove("GITHUB_HEAD_REF");
        if let Some(event) = event {
            cmd.env("GITHUB_EVENT_NAME", event);
        }
        if let Some(head_ref) = head_ref {
            cmd.env("GITHUB_HEAD_REF", head_ref);
        }
        cmd.output().unwrap().status.code()
    };

    let work_branch = format!("{slug}/work");
    assert_eq!(
        run_script(Some("pull_request"), Some(&work_branch)),
        Some(0)
    );
    assert!(!home.exists());
    assert!(!logs.exists());
    assert_eq!(files_below(repo.path()), before);

    // Non-pull-request event, integration branch, invalid non-todo /work ref,
    // and a different todo's work branch each fail enforcement.
    assert_ne!(run_script(Some("push"), Some(&work_branch)), Some(0));
    assert_ne!(run_script(Some("pull_request"), Some("integrate")), Some(0));
    assert_ne!(
        run_script(Some("pull_request"), Some("BadCase/work")),
        Some(0)
    );
    assert_ne!(
        run_script(Some("pull_request"), Some("other-todo/work")),
        Some(0)
    );

    // Stale target-lens unit fails both target CLI and <slug>/work PR script.
    let guide_changed = policy("Guide", "Follow the revised guide.");
    repo.write(
        &format!("docs/domain/acme/policy/guide.{slug}.md"),
        &guide_changed,
    );
    let (code, stale_target_units) = units(&env, &repo, &["--target", slug, "--json"]);
    assert_eq!(code, Some(3));
    let report: serde_json::Value = serde_json::from_str(&stale_target_units).unwrap();
    assert_eq!(report["stale"].as_array().unwrap().len(), 1);
    assert_ne!(
        run_script(Some("pull_request"), Some(&work_branch)),
        Some(0)
    );

    // Renewing the unit to an over-budget body still fails both target budget
    // CLI and the <slug>/work PR script.
    repo.write(
        "docs/_compressed/domain/acme/policy/guide.md",
        &unit(
            &prose_digest(&guide_changed),
            "- MUST follow revised guide\n",
        ),
    )
    .write(
        "docs/_compressed/general/policy/wide.md",
        &unit(
            &prose_digest(&wide_delivered),
            &format!("- MUST apply: {}\n", "x".repeat(25_000)),
        ),
    );
    let (code, over_target_budget) = budget(&env, &repo, &["--target", slug, "--json"]);
    assert_eq!(code, Some(1));
    let report: serde_json::Value = serde_json::from_str(&over_target_budget).unwrap();
    assert_eq!(report["passed"].as_bool(), Some(false));
    assert_eq!(
        entrypoint(&report, "codex")["over_budget"].as_bool(),
        Some(false)
    );
    assert_eq!(
        entrypoint(&report, "antigravity")["over_budget"].as_bool(),
        Some(true)
    );
    assert_ne!(
        run_script(Some("pull_request"), Some(&work_branch)),
        Some(0)
    );

    insta::assert_snapshot!(
        "pre_fold_target_lens",
        format!(
            "TARGET_UNITS\n{target_units}\nTARGET_BUDGET\n{target_budget}\nCURRENT_UNITS\n{current_units}\nCURRENT_BUDGET\n{current_budget}\nOTHER_UNITS\n{other_units}\nOTHER_BUDGET\n{other_budget}\nSTALE_TARGET_UNITS\n{stale_target_units}\nOVER_TARGET_BUDGET\n{over_target_budget}"
        )
    );
}
