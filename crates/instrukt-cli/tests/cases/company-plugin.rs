//! A company's knowledge as a Claude plugin, rendered by the hidden
//! `instrukt docs skills` routine from the release company base and the
//! company's ordinary project position
//! (`docs/project/spec/feature/publication/company-plugin.md`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use assert_cmd::assert::Assert;
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use serde_json::Value;

use crate::common::{self, Repo, TestEnv};

const SKILL: &str = "skills/acme/SKILL.md";
const CATALOG: &str = ".claude-plugin/marketplace.json";

/// The manifest an earlier renderer left, whose version a versionless
/// catalog entry holds.
const EARLIER_MANIFEST: &str = "plugins/acme/.claude-plugin/plugin.json";

/// Where the skill carries the company's own documents.
const PROJECT: &str = "skills/acme/references/project/company-acme";

/// The catalog the repository already holds: another plugin, members
/// instrukt does not know, and a layout instrukt does not write.
const CATALOG_TEXT: &str = "{\"name\":\"acme-tools\",\"owner\":{\"name\":\"Acme Workshop\"},\"metadata\":{\"pluginRoot\":\"./plugins\"},\"plugins\":[{\"name\":\"workshop\",\"source\":\"./workshop\",\"category\":\"tools\"}]}\n";

/// A delivered concept titled `title`, saying `what`, with `reads` as its
/// required reads.
fn concept(title: &str, description: &str, reads: &str, what: &str) -> String {
    let reads = if reads.is_empty() {
        String::new()
    } else {
        format!("\n## Required reads\n\n{reads}")
    };
    format!(
        "---\ndescription: {description}\n---\n\n# {title} — Concept\n{reads}\n## What\n\n{what}\n\n## Why\n\nSo everyone works from it.\n"
    )
}

/// A company's repository: a project layer declaring Acme's company
/// identity, an ordinary project index that expands one concept and lists
/// two, a concept only a required read reaches, and the catalog.
fn company(env: &TestEnv) -> Repo {
    let repo = env.git_repo("acme");
    repo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme Bicycles\n"),
    )
    .write("company.yaml", "schema_version: 8\ncompany: acme\n")
    .write(
        "docs/project/index.yaml",
        "expanded:\n  - project/company-acme/concept/company\nlisted:\n  - project/company-acme/concept/systems\n  - project/company-acme/concept/suppliers\n",
    )
    .write(
        "docs/project/concept/company.md",
        &concept(
            "Acme",
            "Who Acme is.",
            "- project/company-acme/concept/people\n",
            "Acme builds bicycles to order.",
        ),
    )
    .write(
        "docs/project/concept/people.md",
        &concept("People", "Who works at Acme.", "", "Everyone at Acme builds."),
    )
    .write(
        "docs/project/concept/systems.md",
        &concept(
            "Systems",
            "The systems Acme works with.",
            "",
            "The workshop runs on ERPNext.",
        ),
    )
    .write(
        "docs/project/concept/suppliers.md",
        &concept(
            "Suppliers",
            "Who supplies Acme's frames, and on what terms.",
            "- project/company-acme/concept/contracts\n",
            "Frames come from two workshops.",
        ),
    )
    .write(
        "docs/project/concept/contracts.md",
        &concept(
            "Contracts",
            "The terms Acme buys frames on.",
            "",
            "Net thirty days.",
        ),
    )
    .write(CATALOG, CATALOG_TEXT);
    repo
}

/// Runs the hidden skill routine in Acme's `repo` with `extra` arguments.
fn skills(env: &TestEnv, repo: &Repo, extra: &[&str]) -> Assert {
    let mut args = vec!["docs", "skills"];
    args.extend_from_slice(extra);
    env.run(repo.path(), args)
}

/// What a command printed, standard output then standard error.
fn printed(assert: &Assert) -> String {
    let output = assert.get_output();
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// A change detector over the whole repository.
fn untouched(repo: &Repo) -> common::Snapshot {
    common::Snapshot::over(vec![], vec![repo.path().to_path_buf()])
}

/// The catalog's entry for Acme's plugin, which is the plugin's manifest.
fn entry(repo: &Repo) -> Value {
    let catalog: Value = serde_json::from_str(&repo.read(CATALOG)).unwrap();
    catalog["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "acme")
        .unwrap()
        .clone()
}

/// The plugin's version, as its catalog entry holds it: three numbers.
fn version(repo: &Repo) -> [u64; 3] {
    let numbers: Vec<u64> = entry(repo)["version"]
        .as_str()
        .unwrap()
        .split('.')
        .map(|number| number.parse().unwrap())
        .collect();
    numbers.try_into().unwrap()
}

// spec: project/instrukt/spec/feature/publication/company-plugin UC-CP1
#[test]
fn an_operator_gives_people_who_work_with_claude_the_companys_own_knowledge() {
    let env = TestEnv::new();
    let repo = company(&env);
    let rendered = skills(&env, &repo, &[]).success();
    insta::assert_snapshot!("company_plugin_rendered", printed(&rendered));
    // The skill carries the authored company base and the company's selected
    // knowledge; each listed document is a file of its own, named with its
    // description; each structured reference names where the skill carries
    // what it names.
    insta::assert_snapshot!("company_plugin_skill", repo.read(SKILL));
    insta::assert_snapshot!(
        "company_plugin_listed_document",
        repo.read(&format!("{PROJECT}/concept/suppliers.md"))
    );
    // The skill stands at the repository's root: no other folder holds the
    // plugin and no other manifest defines it.
    assert!(!repo.path().join("plugins").exists());

    // The catalog lists the plugin with that skill; every other entry and
    // member keeps its value and its place.
    let before: Value = serde_json::from_str(CATALOG_TEXT).unwrap();
    let after: Value = serde_json::from_str(&repo.read(CATALOG)).unwrap();
    let members =
        |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(members(&after), members(&before));
    for member in ["name", "owner", "metadata"] {
        assert_eq!(after[member], before[member], "{member}");
    }
    let plugins = after["plugins"].as_array().unwrap();
    assert_eq!(plugins.len(), 2);
    assert_eq!(plugins[0], before["plugins"][0]);
    insta::assert_snapshot!(
        "company_plugin_entry",
        serde_json::to_string_pretty(&plugins[1]).unwrap()
    );

    // A document requires something outside its declared company body: the
    // rendering names the document and the reference, and changes nothing.
    repo.write(
        "docs/project/concept/systems.md",
        &concept(
            "Systems",
            "The systems Acme works with.",
            "- general/concept/erp\n",
            "The workshop runs on ERPNext.",
        ),
    );
    let before = untouched(&repo);
    let refused = skills(&env, &repo, &[]).code(1);
    insta::assert_snapshot!("company_plugin_reference_outside", printed(&refused));
    assert_eq!(before.changed(), Vec::<std::path::PathBuf>::new());
}

// spec: project/instrukt/spec/feature/publication/company-plugin UC-CP2
#[test]
fn an_operator_publishes_a_new_version_exactly_when_the_knowledge_changed() {
    let env = TestEnv::new();
    let repo = company(&env);
    skills(&env, &repo, &[]).success();
    // The repository's plugin is already in a release series of its own,
    // as one an earlier renderer left: its entry holds no version, and the
    // manifest that renderer wrote holds it.
    let rendered = version(&repo);
    let first = [rendered[0] + 2, rendered[1] + 3, rendered[2] + 4];
    let catalog = repo.read(CATALOG).replace(
        &format!(
            "\"version\": \"{}.{}.{}\",\n",
            rendered[0], rendered[1], rendered[2]
        ),
        "",
    );
    repo.write(CATALOG, &catalog);
    assert!(entry(&repo).get("version").is_none());
    let manifest = format!(
        "{{\"name\": \"acme\", \"version\": \"{}.{}.{}\"}}\n",
        first[0], first[1], first[2]
    );
    repo.write(EARLIER_MANIFEST, &manifest);

    // The entry carries that version forward; the manifest stays as it was.
    skills(&env, &repo, &[]).success();
    assert_eq!(version(&repo), first);
    assert_eq!(repo.read(EARLIER_MANIFEST), manifest);

    // Nothing changed: no file is changed and the version is as it was.
    let before = untouched(&repo);
    skills(&env, &repo, &[]).success();
    assert_eq!(before.changed(), Vec::<std::path::PathBuf>::new());
    assert_eq!(version(&repo), first);

    // A document changes: the plugin holds the change, one step higher.
    repo.write(
        "docs/project/concept/systems.md",
        &concept(
            "Systems",
            "The systems Acme works with.",
            "",
            "The workshop runs on ERPNext and orders arrive by email.",
        ),
    );
    skills(&env, &repo, &[]).success();
    insta::assert_snapshot!(
        "company_plugin_changed_document",
        repo.read(&format!("{PROJECT}/concept/systems.md"))
    );
    assert_eq!(version(&repo), [first[0], first[1], first[2] + 1]);

    // Rendering once more changes nothing.
    let before = untouched(&repo);
    skills(&env, &repo, &[]).success();
    assert_eq!(before.changed(), Vec::<std::path::PathBuf>::new());
}

// spec: project/instrukt/spec/feature/publication/company-plugin UC-CP3
#[test]
fn an_operator_learns_before_a_merge_whether_the_knowledge_still_renders() {
    let env = TestEnv::new();
    let repo = company(&env);
    skills(&env, &repo, &[]).success();
    repo.commit("the company's knowledge and its plugin");

    // A branch changes a document without rendering the plugin: the
    // validation passes, and nothing changes.
    repo.git(["checkout", "--quiet", "-b", "suppliers"]);
    repo.write(
        "docs/project/concept/contracts.md",
        &concept(
            "Contracts",
            "The terms Acme buys frames on.",
            "",
            "Net sixty days.",
        ),
    );
    repo.commit("longer terms");
    let before = untouched(&repo);
    skills(&env, &repo, &["--validate"]).success();
    assert_eq!(before.changed(), Vec::<std::path::PathBuf>::new());
    skills(&env, &repo, &["--check"]).code(1);

    // The change names a declared prerequisite that is missing: the
    // validation names the source and the prerequisite, and nothing changes.
    repo.write(
        "docs/project/concept/suppliers.md",
        &concept(
            "Suppliers",
            "Who supplies Acme's frames, and on what terms.",
            "- project/company-acme/concept/contracts\n- project/company-acme/concept/terms\n",
            "Frames come from two workshops.",
        ),
    );
    let before = untouched(&repo);
    let refused = skills(&env, &repo, &["--validate"]).code(1);
    insta::assert_snapshot!("company_plugin_missing_prerequisite", printed(&refused));
    assert_eq!(before.changed(), Vec::<std::path::PathBuf>::new());
}

// spec: project/instrukt/spec/feature/publication/company-plugin UC-CP4
#[test]
fn an_operator_learns_whether_the_held_plugin_matches_its_documents() {
    let env = TestEnv::new();
    let repo = company(&env);
    skills(&env, &repo, &[]).success();

    // The plugin matches its documents: the check passes, and nothing
    // changes.
    let before = untouched(&repo);
    skills(&env, &repo, &["--check"]).success();
    assert_eq!(before.changed(), Vec::<std::path::PathBuf>::new());

    // A document changes: the check names each file of the plugin that is
    // behind, and nothing changes.
    repo.write(
        "docs/project/concept/people.md",
        &concept(
            "People",
            "Who works at Acme.",
            "",
            "Everyone at Acme builds and rides.",
        ),
    );
    let before = untouched(&repo);
    let behind = skills(&env, &repo, &["--check"]).code(1);
    insta::assert_snapshot!("company_plugin_behind", printed(&behind));
    assert_eq!(before.changed(), Vec::<std::path::PathBuf>::new());
}

// spec: project/instrukt/spec/feature/publication/company-plugin UC-CP5
#[test]
fn company_capabilities_project_into_the_published_skill_and_fail_closed() {
    let env = TestEnv::new();
    let repo = company(&env);
    let make_company_yaml = |purpose: &str, members_block: &str, excluded_extra: &str| {
        format!(
            r#"schema_version: 8
company: acme
connectors:
  ops:
    kind: slack
    handle: "@ops"
    purpose: "{purpose}"
    admit: admins_only
    session_scope: company
    context_messages: 5
    app_token: "${{OPS_APP_TOKEN}}"
    bot_token: "${{OPS_BOT_TOKEN}}"
mcp:
  erpnext:
    url: https://erp.example.com/api/v2/mcp
    description: Operate Acme ERPNext records
    speaker_login: sign-in
members:
{members_block}webhooks:
  erp:
    verify: native
    secret: "${{ERP_WEBHOOK_SECRET}}"
{excluded_extra}"#
        )
    };
    let initial_members = r#"  anna:
    name: Anna Bakker
    email: anna@acme.example
    credentials:
      erpnext: "${ANNA_ERP_KEY}"
  zoe:
    email: zoe@acme.example
"#;
    repo.write(
        "company.yaml",
        &make_company_yaml(
            "Deployments and incidents",
            initial_members,
            "profiles: [default]\n",
        ),
    );

    skills(&env, &repo, &[]).success();
    let skill = repo.read(SKILL);
    insta::assert_snapshot!("company_plugin_capabilities_skill", &skill);

    let v0 = version(&repo);

    // Changing a projected field updates SKILL.md and increments the patch version by 1.
    repo.write(
        "company.yaml",
        &make_company_yaml(
            "Deployments, incidents, and releases",
            initial_members,
            "profiles: [default]\n",
        ),
    );
    skills(&env, &repo, &[]).success();
    assert_eq!(version(&repo), [v0[0], v0[1], v0[2] + 1]);
    assert_ne!(repo.read(SKILL), skill);
    let v1 = version(&repo);

    // Changing an excluded setting or member binding leaves SKILL.md and the plugin version unchanged.
    let updated_members = r#"  anna:
    name: Anna de Vries
    email: anna@acme.example
    credentials:
      erpnext: "${ANNA_ERP_KEY}"
  bram:
    name: Bram Jansen
    email: bram@acme.example
"#;
    repo.write(
        "company.yaml",
        &make_company_yaml(
            "Deployments, incidents, and releases",
            updated_members,
            "profiles: [default, night]\n",
        ),
    );
    let before_excluded = untouched(&repo);
    skills(&env, &repo, &[]).success();
    assert_eq!(before_excluded.changed(), Vec::<std::path::PathBuf>::new());
    assert_eq!(version(&repo), v1);

    // Invalid company.yaml fails closed without modifying skills/acme/ or catalog.
    let skill_before = repo.read(SKILL);
    let catalog_before = repo.read(CATALOG);
    repo.write("company.yaml", "schema_version: 8\ncompany: wrong\n");
    let before_invalid = untouched(&repo);
    let invalid_out = printed(&skills(&env, &repo, &[]).code(1));
    insta::assert_snapshot!("company_plugin_capabilities_invalid", invalid_out);
    assert_eq!(before_invalid.changed(), Vec::<std::path::PathBuf>::new());
    assert_eq!(repo.read(SKILL), skill_before);
    assert_eq!(repo.read(CATALOG), catalog_before);

    // Absent company.yaml fails closed without modifying skills/acme/ or catalog.
    std::fs::remove_file(repo.path().join("company.yaml")).unwrap();
    let before_absent = untouched(&repo);
    let absent_out = printed(&skills(&env, &repo, &[]).code(1));
    insta::assert_snapshot!("company_plugin_capabilities_absent", absent_out);
    assert_eq!(before_absent.changed(), Vec::<std::path::PathBuf>::new());
    assert_eq!(repo.read(SKILL), skill_before);
    assert_eq!(repo.read(CATALOG), catalog_before);

    // Symlinked company.yaml fails closed without modifying skills/acme/ or catalog.
    let outside = env.path("outside-company.yaml");
    std::fs::write(&outside, "schema_version: 8\ncompany: acme\n").unwrap();
    std::os::unix::fs::symlink(&outside, repo.path().join("company.yaml")).unwrap();
    let before_symlink = untouched(&repo);
    let symlink_out = printed(&skills(&env, &repo, &[]).code(1));
    insta::assert_snapshot!("company_plugin_capabilities_symlink", symlink_out);
    assert_eq!(before_symlink.changed(), Vec::<std::path::PathBuf>::new());
    assert_eq!(repo.read(SKILL), skill_before);
    assert_eq!(repo.read(CATALOG), catalog_before);
}

// spec: project/instrukt/spec/feature/publication/company-plugin UC-CP6
#[test]
fn company_skill_excludes_local_snippets_and_ships_knowledge_source_of_truth_principle() {
    let env = TestEnv::new();
    let repo = env.git_repo("acme");
    let doc = |title: &str, visibility: &str, reads: &str, see_also: &str| {
        let vis = if visibility.is_empty() {
            String::new()
        } else {
            format!("visibility: {visibility}\n")
        };
        let reads = if reads.is_empty() {
            String::new()
        } else {
            format!("\n## Required reads\n\n{reads}")
        };
        let see_also = if see_also.is_empty() {
            String::new()
        } else {
            format!("\n## See Also\n\n{see_also}")
        };
        format!(
            "---\ndescription: {title} doc.\n{vis}---\n\n# {title} — Concept\n{reads}\n## What\n\n{title} body.\n\n## Why\n\nSo everyone works from it.\n{see_also}"
        )
    };
    repo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme Bicycles\n"),
    )
    .write("company.yaml", "schema_version: 8\ncompany: acme\n")
    .write(
        "docs/project/index.yaml",
        "expanded:\n  - project/company-acme/concept/local-expanded\n  - project/company-acme/concept/internal-expanded\n  - project/company-acme/concept/public-expanded\nlisted:\n  - project/company-acme/concept/local-listed\n  - project/company-acme/concept/internal-listed\n  - project/company-acme/concept/public-listed\n",
    )
    .write(
        "docs/project/concept/local-expanded.md",
        &doc("LocalExpanded", "local", "", ""),
    )
    .write(
        "docs/project/concept/internal-expanded.md",
        &doc("InternalExpanded", "internal", "", ""),
    )
    .write(
        "docs/project/concept/public-expanded.md",
        &doc("PublicExpanded", "public", "", ""),
    )
    .write(
        "docs/project/concept/local-listed.md",
        &doc("LocalListed", "local", "", ""),
    )
    .write(
        "docs/project/concept/internal-listed.md",
        &doc("InternalListed", "", "", ""),
    )
    .write(
        "docs/project/concept/public-listed.md",
        &doc("PublicListed", "public", "", ""),
    )
    .write(
        "docs/project/procedure/local-trigger.md",
        "---\ndescription: Local trigger.\nvisibility: local\nactivation_trigger: When on host.\n---\n\n# LocalTrigger — Procedure\n\n## Goal\n\nHost only.\n\n## Preconditions\n\nNone.\n\n## Steps\n\nRun.\n\n## Outputs\n\nDone.\n\n## Recovery\n\nRetry.\n",
    )
    .write(CATALOG, CATALOG_TEXT);

    skills(&env, &repo, &[]).success();
    let skill_text = repo.read(SKILL);
    let catalog_text = repo.read(CATALOG);
    insta::assert_snapshot!("company_plugin_visibility_skill", &skill_text);

    // Every local document is omitted from references/ while internal & public listed docs are present.
    assert!(
        !repo
            .path()
            .join(format!("{PROJECT}/concept/local-expanded.md"))
            .exists()
    );
    assert!(
        !repo
            .path()
            .join(format!("{PROJECT}/concept/local-listed.md"))
            .exists()
    );
    assert!(
        !repo
            .path()
            .join(format!("{PROJECT}/procedure/local-trigger.md"))
            .exists()
    );
    assert!(
        repo.path()
            .join(format!("{PROJECT}/concept/internal-listed.md"))
            .is_file()
    );
    assert!(
        repo.path()
            .join(format!("{PROJECT}/concept/public-listed.md"))
            .is_file()
    );

    // Internal document requiring a local document fails visibility closure with untouched outputs.
    repo.write(
        "docs/project/concept/internal-expanded.md",
        &doc(
            "InternalExpanded",
            "internal",
            "- project/company-acme/concept/local-expanded\n",
            "",
        ),
    );
    let before = untouched(&repo);
    let req_refused = printed(&skills(&env, &repo, &[]).code(1));
    assert_eq!(before.changed(), Vec::<std::path::PathBuf>::new());
    assert_eq!(repo.read(SKILL), skill_text);
    assert_eq!(repo.read(CATALOG), catalog_text);

    // Public document citing a local document in See Also fails standalone admission with untouched outputs.
    repo.write(
        "docs/project/concept/internal-expanded.md",
        &doc("InternalExpanded", "internal", "", ""),
    )
    .write(
        "docs/project/concept/public-expanded.md",
        &doc(
            "PublicExpanded",
            "public",
            "",
            "- project/company-acme/concept/local-listed\n",
        ),
    );
    let before = untouched(&repo);
    let see_also_refused = printed(&skills(&env, &repo, &[]).code(1));
    assert_eq!(before.changed(), Vec::<std::path::PathBuf>::new());
    assert_eq!(repo.read(SKILL), skill_text);
    assert_eq!(repo.read(CATALOG), catalog_text);

    insta::assert_snapshot!(
        "company_plugin_visibility_refusals",
        format!("REQUIRED_READ\n{req_refused}\nSEE_ALSO\n{see_also_refused}")
    );
}

// spec: project/instrukt/spec/feature/publication/company-plugin UC-CP7
#[test]
fn company_capabilities_projects_scheduled_subscribed_hybrid_and_paused_procedures() {
    let env = TestEnv::new();
    let repo = env.git_repo("acme");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme Bicycles\n"
        ),
    )
    .write(
        "company.yaml",
        "schema_version: 8\ncompany: acme\ntimezone: Europe/Lisbon\nprocedures:\n  hybrid:\n    procedure: erpnext/procedure/sync-orders\n    schedule: '0 8 * * 1-5'\n    catch_up: once\n    subscriptions:\n      - erpnext.sales_order.*\n    role: custom-sync-role\n  overdue:\n    procedure: erpnext/procedure/overdue-digest\n    schedule: '0 9 * * 1'\n    catch_up: once\n    enabled: true\n  paused-sub:\n    procedure: project/company-acme/procedure/custom-alert\n    subscriptions:\n      - erpnext.invoice.overdue\n      - erpnext.payment.*\n    enabled: false\n    role: hidden-role\n",
    )
    .write("docs/project/index.yaml", "listed: []\n")
    .write(CATALOG, CATALOG_TEXT);

    skills(&env, &repo, &[]).success();
    let skill_v1 = repo.read(SKILL);
    let catalog_v1 = repo.read(CATALOG);

    env.run(repo.path(), ["docs", "render"]).success();
    let agents_md = repo.read("AGENTS.md");

    for (label, content) in [("SKILL.md", &skill_v1), ("AGENTS.md", &agents_md)] {
        assert!(
            content.contains("## Company Capabilities"),
            "{label}: {content}"
        );
        assert!(
            content.contains("### Configured Procedures"),
            "{label}: {content}"
        );
        assert!(
            content.contains("Timezone: `Europe/Lisbon`"),
            "{label}: {content}"
        );
        assert!(
            content.contains(
                "- `hybrid` — `erpnext/procedure/sync-orders` (`0 8 * * 1-5`, catch_up `once`, subscriptions `erpnext.sales_order.*`, enabled)"
            ),
            "{label}: {content}"
        );
        assert!(
            content.contains(
                "- `overdue` — `erpnext/procedure/overdue-digest` (`0 9 * * 1`, catch_up `once`, enabled)"
            ),
            "{label}: {content}"
        );
        assert!(
            content.contains(
                "- `paused-sub` — `project/company-acme/procedure/custom-alert` (subscriptions `erpnext.invoice.overdue`, `erpnext.payment.*`, paused)"
            ),
            "{label}: {content}"
        );
        assert!(
            !content.contains("custom-sync-role") && !content.contains("hidden-role"),
            "internal role overrides must never appear in {label}: {content}"
        );
    }

    // Changing only an excluded `role` override leaves SKILL.md and plugin version unchanged.
    repo.write(
        "company.yaml",
        "schema_version: 8\ncompany: acme\ntimezone: Europe/Lisbon\nprocedures:\n  hybrid:\n    procedure: erpnext/procedure/sync-orders\n    schedule: '0 8 * * 1-5'\n    catch_up: once\n    subscriptions:\n      - erpnext.sales_order.*\n    role: another-internal-role\n  overdue:\n    procedure: erpnext/procedure/overdue-digest\n    schedule: '0 9 * * 1'\n    catch_up: once\n    enabled: true\n  paused-sub:\n    procedure: project/company-acme/procedure/custom-alert\n    subscriptions:\n      - erpnext.invoice.overdue\n      - erpnext.payment.*\n    enabled: false\n    role: different-hidden-role\n",
    );
    skills(&env, &repo, &[]).success();
    assert_eq!(repo.read(SKILL), skill_v1);
    assert_eq!(repo.read(CATALOG), catalog_v1);

    // Changing a projected field (enabling `paused-sub`) updates SKILL.md and bumps patch version.
    repo.write(
        "company.yaml",
        "schema_version: 8\ncompany: acme\ntimezone: Europe/Lisbon\nprocedures:\n  hybrid:\n    procedure: erpnext/procedure/sync-orders\n    schedule: '0 8 * * 1-5'\n    catch_up: once\n    subscriptions:\n      - erpnext.sales_order.*\n  overdue:\n    procedure: erpnext/procedure/overdue-digest\n    schedule: '0 9 * * 1'\n    catch_up: once\n    enabled: true\n  paused-sub:\n    procedure: project/company-acme/procedure/custom-alert\n    subscriptions:\n      - erpnext.invoice.overdue\n      - erpnext.payment.*\n    enabled: true\n",
    );
    skills(&env, &repo, &[]).success();
    let skill_v2 = repo.read(SKILL);
    let catalog_v2 = repo.read(CATALOG);
    assert!(
        skill_v2.contains(
            "- `paused-sub` — `project/company-acme/procedure/custom-alert` (subscriptions `erpnext.invoice.overdue`, `erpnext.payment.*`, enabled)"
        ),
        "{skill_v2}"
    );
    assert_ne!(catalog_v2, catalog_v1);
}
