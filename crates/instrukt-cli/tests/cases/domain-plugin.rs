//! A domain's operating knowledge published as a standalone skill at its
//! repository's root (`docs/project/spec/feature/publication/domain-plugin.md`),
//! rendered by the hidden `instrukt docs skills` routine.
use std::path::PathBuf;

use assert_cmd::assert::Assert;
use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::common::{self, Repo, TestEnv};

const CATALOG: &str = ".claude-plugin/marketplace.json";

/// A hand-written skill the rendering never owns.
const HAND_WRITTEN: &str = "skills/workshop-notes/SKILL.md";
const HAND_WRITTEN_TEXT: &str =
    "---\nname: workshop-notes\ndescription: Notes kept by hand.\n---\n\n# Workshop notes\n";

/// The machine's own configuration: a runtime mapping whose session values a
/// local read would resolve.
fn machine_config() -> String {
    format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nagents: {{}}\n")
}

/// The taxonomies these documents are written in.
#[derive(Clone, Copy)]
enum Taxonomy {
    Concept,
    Procedure,
    Policy,
}

/// A delivered snippet of `taxonomy` titled `title`, with `extra`
/// frontmatter lines, `reads` as its required reads and `body` closing its
/// last section.
fn snippet(taxonomy: Taxonomy, title: &str, extra: &str, reads: &str, body: &str) -> String {
    let (name, suffix, sections): (&str, &str, &[&str]) = match taxonomy {
        Taxonomy::Concept => ("concept", "Concept", &["What", "Why"]),
        Taxonomy::Procedure => (
            "procedure",
            "Procedure",
            &["Goal", "Preconditions", "Steps", "Outputs", "Recovery"],
        ),
        Taxonomy::Policy => (
            "policy",
            "Policy",
            &["Rules", "Rationale", "Scope", "Enforcement", "Exceptions"],
        ),
    };
    let mut text =
        format!("---\ndescription: The {title} {name}.\n{extra}---\n\n# {title} — {suffix}\n");
    if !reads.is_empty() {
        text.push_str(&format!("\n## Required reads\n\n{reads}"));
    }
    for section in sections {
        text.push_str(&format!("\n## {section}\n\nText.\n"));
    }
    text.push_str(body);
    text
}

/// A non-company repository declaring project `demo` and GitHub repository
/// `acme/demo`, with a hand-written skill.
fn repository(env: &TestEnv) -> Repo {
    let repo = env.git_repo("demo");
    repo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ngithub:\n  repository: acme/demo\n"),
    )
    .write(HAND_WRITTEN, HAND_WRITTEN_TEXT);
    repo
}

/// The `shop` domain: one expanded policy, a listed procedure that requires
/// the inlined policy and a concept with its own domain prerequisite and
/// cites a carried concept in its prose, and a triggered procedure.
fn shop(repo: &Repo) {
    repo.write(
        "docs/domain/shop/index.yaml",
        "description: How the shop takes and fulfils orders.\nexpanded: [shop/policy/orders]\nlisted: [shop/procedure/fulfil]\n",
    )
    .write(
        "docs/domain/shop/policy/orders.md",
        &snippet(Taxonomy::Policy, "Orders", "", "", ""),
    )
    .write(
        "docs/domain/shop/procedure/fulfil.md",
        &snippet(
            Taxonomy::Procedure,
            "Fulfil",
            "",
            "- shop/policy/orders\n- [shop/concept/stock](../concept/stock.md)\n",
            "\nCheck the stock as shop/concept/stock explains, then ship.\n\n## See Also\n\n- shop/concept/stock\n",
        ),
    )
    .write(
        "docs/domain/shop/concept/stock.md",
        &snippet(Taxonomy::Concept, "Stock", "", "- shop/concept/warehouse\n", ""),
    )
    .write(
        "docs/domain/shop/concept/warehouse.md",
        &snippet(Taxonomy::Concept, "Warehouse", "", "", ""),
    )
    .write(
        "docs/domain/shop/procedure/refund.md",
        &snippet(
            Taxonomy::Procedure,
            "Refund",
            "activation_trigger: A customer asks for their money back.\n",
            "",
            "",
        ),
    );
}

/// Runs the hidden skill routine in `repo` with `extra` arguments.
fn skills(env: &TestEnv, repo: &Repo, extra: &[&str]) -> Assert {
    let mut args = vec!["docs", "skills"];
    args.extend_from_slice(extra);
    env.run(repo.path(), args)
}

/// A change detector over the whole repository.
fn untouched(repo: &Repo) -> common::Snapshot {
    common::Snapshot::over(vec![], vec![repo.path().to_path_buf()])
}

/// The names of the catalog's plugin entries, in order; none when the
/// catalog is no JSON object listing plugins.
fn entries(repo: &Repo) -> Vec<String> {
    let catalog: Value = serde_json::from_str(&repo.read(CATALOG)).unwrap_or(Value::Null);
    catalog["plugins"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["name"].as_str().map(str::to_owned))
        .collect()
}

// spec: project/instrukt/spec/feature/publication/domain-plugin UC-DP1
#[test]
fn an_operator_publishes_a_domains_knowledge_as_a_standalone_skill() {
    let env = TestEnv::new();
    let repo = repository(&env);
    shop(&repo);
    skills(&env, &repo, &[]).success();

    // The main file holds the expanded policy in full, names the listed and
    // triggered procedures by their reference files and states once how to
    // read the skill.
    insta::assert_snapshot!("domain_skill_main_file", repo.read("skills/shop/SKILL.md"));
    // The listed procedure's required reads point to the main file for the
    // inlined policy and to the reference file of the concept; its prose
    // citation is unchanged.
    insta::assert_snapshot!(
        "domain_skill_listed_document",
        repo.read("skills/shop/references/procedure/fulfil.md")
    );
    // Every transitive own prerequisite and the triggered procedure are
    // carried as reference files.
    for carried in [
        "skills/shop/references/concept/stock.md",
        "skills/shop/references/concept/warehouse.md",
        "skills/shop/references/procedure/refund.md",
    ] {
        assert!(repo.path().join(carried).is_file(), "{carried}");
    }
    assert!(
        !repo
            .path()
            .join("skills/shop/references/policy/orders.md")
            .exists()
    );

    // The catalog lists the domain's skill at the repository's root; the
    // hand-written skill is untouched.
    let catalog: Value = serde_json::from_str(&repo.read(CATALOG)).unwrap();
    insta::assert_snapshot!(
        "domain_skill_catalog",
        serde_json::to_string_pretty(&catalog).unwrap()
    );
    assert_eq!(repo.read(HAND_WRITTEN), HAND_WRITTEN_TEXT);
}

// spec: project/instrukt/spec/feature/publication/domain-plugin UC-DP2
#[test]
fn an_operator_receives_the_shipped_generic_text_in_every_skill() {
    let env = TestEnv::new();
    // The computer's own configuration maps a runtime whose session values a
    // local read would resolve.
    let config = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(config, machine_config()).unwrap();
    let repo = repository(&env);
    repo.write(
        "docs/domain/crew/index.yaml",
        "description: How the crew hands work on.\nexpanded: [crew/procedure/hand-on]\n",
    )
    .write(
        "docs/domain/crew/procedure/hand-on.md",
        &snippet(
            Taxonomy::Procedure,
            "Hand on",
            "",
            "",
            "\n<!-- @config: runtime.dispatch -->\n",
        ),
    );
    skills(&env, &repo, &[]).success();
    // The placeholder holds the release's generic text, whatever the
    // computer's own configuration would resolve.
    insta::assert_snapshot!(
        "domain_skill_generic_value",
        repo.read("skills/crew/SKILL.md")
    );
}

// spec: project/instrukt/spec/feature/publication/domain-plugin UC-DP3
#[test]
fn an_operator_opts_a_rendered_domain_out_of_skill_publication() {
    let env = TestEnv::new();
    let repo = repository(&env);
    shop(&repo);
    skills(&env, &repo, &[]).success();
    // Another plugin is listed beside the domain's skill.
    let catalog = repo.read(CATALOG).replacen(
        "\"plugins\": [",
        "\"plugins\": [\n    {\n      \"name\": \"workshop\",\n      \"source\": \"./workshop\"\n    },",
        1,
    );
    repo.write(CATALOG, &catalog);
    assert_eq!(entries(&repo), ["workshop", "shop"]);

    repo.write(
        "docs/domain/shop/index.yaml",
        "description: How the shop takes and fulfils orders.\nskill: false\nexpanded: [shop/policy/orders]\nlisted: [shop/procedure/fulfil]\n",
    );
    skills(&env, &repo, &[]).success();

    // The domain's folder and entry are gone; the hand-written skill and
    // the other plugin's entry stay as they were.
    assert!(!repo.path().join("skills/shop").exists());
    assert_eq!(entries(&repo), ["workshop"]);
    let catalog: Value = serde_json::from_str(&repo.read(CATALOG)).unwrap();
    assert_eq!(
        catalog["plugins"][0],
        serde_json::json!({ "name": "workshop", "source": "./workshop" })
    );
    assert_eq!(repo.read(HAND_WRITTEN), HAND_WRITTEN_TEXT);
}

// spec: project/instrukt/spec/feature/publication/domain-plugin UC-DP4
#[test]
fn a_repository_without_skill_enabled_positions_receives_no_empty_catalog() {
    let env = TestEnv::new();
    let repo = repository(&env);
    repo.write(
        "docs/domain/local/index.yaml",
        "description: Knowledge kept local.\nskill: false\nexpanded: [local/concept/thing]\n",
    )
    .write(
        "docs/domain/local/concept/thing.md",
        &snippet(Taxonomy::Concept, "Thing", "", "", ""),
    );
    let before = untouched(&repo);
    skills(&env, &repo, &[]).success();

    // No catalog and no skill folder appear; the hand-written skill is all
    // `skills/` holds.
    assert_eq!(before.changed(), Vec::<PathBuf>::new());
    assert!(!repo.path().join(CATALOG).exists());
    assert!(!repo.path().join("skills/local").exists());
    assert_eq!(repo.read(HAND_WRITTEN), HAND_WRITTEN_TEXT);
}

// spec: project/instrukt/spec/feature/publication/domain-plugin UC-DP5
#[test]
fn an_operator_publishes_a_domain_skill_with_compressed_baseline_units_and_opt_out() {
    let env = TestEnv::new();
    let repo = repository(&env);
    let orders = snippet(Taxonomy::Policy, "Orders", "", "", "");
    let shipping = snippet(Taxonomy::Policy, "Shipping", "", "", "");
    let orders_body = orders.split_once("\n---\n").unwrap().1;
    let orders_digest = hex::encode(Sha256::digest(orders_body.as_bytes()));
    repo.write(
        "docs/domain/shop/index.yaml",
        "description: How the shop takes and fulfils orders.\ncompression: baseline\nexpanded:\n  - shop/policy/orders\n  - shop/policy/shipping\n",
    )
    .write("docs/domain/shop/policy/orders.md", &orders)
    .write("docs/domain/shop/policy/shipping.md", &shipping)
    .write(
        "docs/_compressed/domain/shop/policy/orders.md",
        &format!("---\nsource_sha256: {orders_digest}\nmodel: test-model\n---\n- MUST validate every order -- prevents losses\n"),
    );

    skills(&env, &repo, &[]).success();
    let compressed_skill = repo.read("skills/shop/SKILL.md");
    let orders_ref = repo.read("skills/shop/references/policy/orders.md");
    assert!(
        !repo
            .path()
            .join("skills/shop/references/policy/shipping.md")
            .exists(),
        "prose-held expanded document is not duplicated into references/"
    );

    // Malformed compressed unit refuses skill rendering without mutating SKILL.md.
    repo.write(
        "docs/_compressed/domain/shop/policy/shipping.md",
        "not a valid unit\n",
    );
    let malformed = skills(&env, &repo, &[]).failure();
    assert_eq!(repo.read("skills/shop/SKILL.md"), compressed_skill);
    let malformed_out = format!(
        "{}{}",
        String::from_utf8_lossy(&malformed.get_output().stdout),
        String::from_utf8_lossy(&malformed.get_output().stderr)
    );
    std::fs::remove_file(
        repo.path()
            .join("docs/_compressed/domain/shop/policy/shipping.md"),
    )
    .unwrap();

    // Turning compression off renders every expanded document in prose with no notation legend.
    repo.write(
        "docs/domain/shop/index.yaml",
        "description: How the shop takes and fulfils orders.\ncompression: off\nexpanded:\n  - shop/policy/orders\n  - shop/policy/shipping\n",
    );
    skills(&env, &repo, &[]).success();
    let prose_skill = repo.read("skills/shop/SKILL.md");
    assert!(
        !repo
            .path()
            .join("skills/shop/references/policy/orders.md")
            .exists(),
        "turning compression off removes the full-prose reference companion"
    );

    insta::assert_snapshot!(
        "domain_skill_compressed_and_opt_out",
        format!(
            "COMPRESSED\n{compressed_skill}\nREFERENCE\n{orders_ref}\nMALFORMED\n{malformed_out}\nPROSE\n{prose_skill}"
        )
    );
}

// spec: project/instrukt/spec/feature/publication/domain-plugin UC-DP6
#[test]
fn domain_skill_excludes_local_snippets_and_refuses_dependencies_on_local_snippets() {
    let env = TestEnv::new();
    let repo = repository(&env);
    repo.write(
        "docs/domain/shop/index.yaml",
        "description: How the shop works.\nexpanded:\n  - shop/policy/local-expanded\n  - shop/policy/internal-expanded\n  - shop/policy/public-expanded\nlisted:\n  - shop/concept/local-listed\n  - shop/concept/internal-listed\n  - shop/concept/public-listed\n",
    )
    .write(
        "docs/domain/shop/policy/local-expanded.md",
        &snippet(Taxonomy::Policy, "LocalExpanded", "visibility: local\n", "", ""),
    )
    .write(
        "docs/domain/shop/policy/internal-expanded.md",
        &snippet(Taxonomy::Policy, "InternalExpanded", "visibility: internal\n", "", ""),
    )
    .write(
        "docs/domain/shop/policy/public-expanded.md",
        &snippet(Taxonomy::Policy, "PublicExpanded", "visibility: public\n", "", ""),
    )
    .write(
        "docs/domain/shop/concept/local-listed.md",
        &snippet(Taxonomy::Concept, "LocalListed", "visibility: local\n", "", ""),
    )
    .write(
        "docs/domain/shop/concept/internal-listed.md",
        &snippet(Taxonomy::Concept, "InternalListed", "", "", ""),
    )
    .write(
        "docs/domain/shop/concept/public-listed.md",
        &snippet(Taxonomy::Concept, "PublicListed", "visibility: public\n", "", ""),
    )
    .write(
        "docs/domain/shop/procedure/local-trigger.md",
        &snippet(
            Taxonomy::Procedure,
            "LocalTrigger",
            "visibility: local\nactivation_trigger: When on host.\n",
            "",
            "",
        ),
    );

    skills(&env, &repo, &[]).success();
    let skill_text = repo.read("skills/shop/SKILL.md");
    let catalog_text = repo.read(CATALOG);
    insta::assert_snapshot!("domain_skill_visibility", &skill_text);

    assert!(
        !repo
            .path()
            .join("skills/shop/references/policy/local-expanded.md")
            .exists()
    );
    assert!(
        !repo
            .path()
            .join("skills/shop/references/concept/local-listed.md")
            .exists()
    );
    assert!(
        !repo
            .path()
            .join("skills/shop/references/procedure/local-trigger.md")
            .exists()
    );
    assert!(
        repo.path()
            .join("skills/shop/references/concept/internal-listed.md")
            .is_file()
    );
    assert!(
        repo.path()
            .join("skills/shop/references/concept/public-listed.md")
            .is_file()
    );

    // Public document requiring a local document fails with untouched outputs.
    repo.write(
        "docs/domain/shop/policy/public-expanded.md",
        &snippet(
            Taxonomy::Policy,
            "PublicExpanded",
            "visibility: public\n",
            "- shop/policy/local-expanded\n",
            "",
        ),
    );
    let before = untouched(&repo);
    let req_refused = skills(&env, &repo, &[]).code(1);
    let req_out = format!(
        "{}{}",
        String::from_utf8_lossy(&req_refused.get_output().stdout),
        String::from_utf8_lossy(&req_refused.get_output().stderr)
    );
    assert_eq!(before.changed(), Vec::<PathBuf>::new());
    assert_eq!(repo.read("skills/shop/SKILL.md"), skill_text);
    assert_eq!(repo.read(CATALOG), catalog_text);

    // Internal document citing a local document in See Also fails with untouched outputs.
    repo.write(
        "docs/domain/shop/policy/public-expanded.md",
        &snippet(
            Taxonomy::Policy,
            "PublicExpanded",
            "visibility: public\n",
            "",
            "",
        ),
    )
    .write(
        "docs/domain/shop/policy/internal-expanded.md",
        &snippet(
            Taxonomy::Policy,
            "InternalExpanded",
            "visibility: internal\n",
            "",
            "\n## See Also\n\n- shop/concept/local-listed\n",
        ),
    );
    let before = untouched(&repo);
    let see_also_refused = skills(&env, &repo, &[]).code(1);
    let see_also_out = format!(
        "{}{}",
        String::from_utf8_lossy(&see_also_refused.get_output().stdout),
        String::from_utf8_lossy(&see_also_refused.get_output().stderr)
    );
    assert_eq!(before.changed(), Vec::<PathBuf>::new());
    assert_eq!(repo.read("skills/shop/SKILL.md"), skill_text);
    assert_eq!(repo.read(CATALOG), catalog_text);

    insta::assert_snapshot!(
        "domain_skill_visibility_refusals",
        format!("REQUIRED_READ\n{req_out}\nSEE_ALSO\n{see_also_out}")
    );
}

/// Every file, from the repository's root, that a member who installs the
/// plugin of the catalog's `entry` receives: Claude's client copies the
/// folder the entry's `source` names, whole.
fn installed(repo: &Repo, entry: &Value) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
    let source = entry["source"]
        .as_str()
        .ok_or("the entry names no source")?;
    let root = repo.path().canonicalize()?;
    let mut files = Vec::new();
    for found in walkdir::WalkDir::new(root.join(source).canonicalize()?)
        .into_iter()
        .filter_entry(|found| found.file_name() != ".git")
    {
        let found = found?;
        if found.file_type().is_file() {
            files.push(found.path().strip_prefix(&root)?.to_owned());
        }
    }
    files.sort();
    Ok(files)
}

// spec: project/instrukt/spec/feature/publication/domain-plugin UC-DP7
#[test]
fn a_member_who_installs_a_domains_skill_receives_that_skill_alone() {
    const LOCAL: &str = "docs/domain/shop/concept/safe.md";
    let env = TestEnv::new();
    let repo = repository(&env);
    shop(&repo);
    repo.write(
        LOCAL,
        &snippet(Taxonomy::Concept, "Safe", "visibility: local\n", "", ""),
    );
    skills(&env, &repo, &[]).success();
    // The catalog an earlier rendering left: its entry names the
    // repository's root, so an installation holds the local document.
    let mut catalog: Value = serde_json::from_str(&repo.read(CATALOG)).unwrap();
    catalog["plugins"][0]["source"] = "./".into();
    catalog["plugins"][0]["skills"] = serde_json::json!(["./skills/shop"]);
    catalog["plugins"][0]["version"] = "1.4.2".into();
    repo.write(CATALOG, &serde_json::to_string_pretty(&catalog).unwrap());
    assert!(
        installed(&repo, &catalog["plugins"][0])
            .unwrap()
            .contains(&PathBuf::from(LOCAL))
    );

    skills(&env, &repo, &[]).success();

    // An installation holds the rendered skill's files and nothing else of
    // the repository, and the entry finds the skill inside it.
    let catalog: Value = serde_json::from_str(&repo.read(CATALOG)).unwrap();
    let entry = &catalog["plugins"][0];
    assert_eq!(
        installed(&repo, entry).unwrap(),
        [
            "skills/shop/SKILL.md",
            "skills/shop/references/concept/stock.md",
            "skills/shop/references/concept/warehouse.md",
            "skills/shop/references/procedure/fulfil.md",
            "skills/shop/references/procedure/refund.md",
        ]
        .map(PathBuf::from)
    );
    let skill = repo
        .path()
        .join(entry["source"].as_str().unwrap())
        .join(entry["skills"][0].as_str().unwrap());
    assert!(skill.join("SKILL.md").is_file());
    // A client that installed the earlier form is offered the new one.
    assert_eq!(entry["version"], "1.4.3");

    // Rendering once more changes nothing.
    let before = untouched(&repo);
    skills(&env, &repo, &[]).success();
    assert_eq!(before.changed(), Vec::<PathBuf>::new());
}
