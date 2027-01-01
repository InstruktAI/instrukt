//! `instrukt docs validate`
//! (`docs/project/spec/feature/docs/snippet-validation.md`).

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helpers: a failed setup step fails the test"
)]

use crate::common;
use common::{Repo, TestEnv};
use instrukt_core::config::PROJECT_SCHEMA_VERSION;

/// A snippet of `taxonomy` with every required section, `extra`
/// frontmatter lines and `body` appended to its last section.
fn snippet(taxonomy: &str, extra: &str, body: &str) -> String {
    let (title, sections): (&str, &[&str]) = match taxonomy {
        "principle" => (
            "Principle",
            &["Principle", "Rationale", "Implications", "Tensions"],
        ),
        "concept" => ("Concept", &["What", "Why"]),
        "policy" => (
            "Policy",
            &["Rules", "Rationale", "Scope", "Enforcement", "Exceptions"],
        ),
        "procedure" => (
            "Procedure",
            &["Goal", "Preconditions", "Steps", "Outputs", "Recovery"],
        ),
        "design" => (
            "Design",
            &[
                "Purpose",
                "Inputs/Outputs",
                "Invariants",
                "Primary flows",
                "Failure modes",
            ],
        ),
        "spec" => ("Spec", &["What it is", "Canonical fields"]),
        other => panic!("no builder for {other}"),
    };
    let mut text = format!("---\ndescription: A {taxonomy}.\n{extra}---\n\n# Sample — {title}\n");
    for section in sections {
        text.push_str(&format!("\n## {section}\n\nText.\n"));
    }
    text.push_str(body);
    text
}

/// The machine's runtime mapping: one agent CLI, `claude`, that dispatch
/// defaults may name.
const MACHINE: &str = "schema_version: 19\nrunner: {runtime: t3}\nagents: {}\n";

/// A repository declaring project `demo` that publishes the `acme` domain,
/// on a machine whose runtime mapping can start `claude`.
fn project(env: &TestEnv) -> Repo {
    let config = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(config, MACHINE).unwrap();
    let repo = env.git_repo("demo");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
        ),
    );
    repo
}

/// A documentation tree that keeps the whole contract: a domain and the
/// project, required reads of every valid form (an id, a bare domain), a
/// domain index, a baseline and every pending carrier.
/// Every delivered snippet is named by an index or a required read, so the
/// run carries no notice.
fn valid_tree(repo: &Repo) {
    repo.write(
        "docs/project/index.yaml",
        "listed: [project/demo/adr/0049-choice, project/demo/design/retired]
",
    );
    repo.write(
        "docs/domain/acme/principle/care.md",
        &snippet("principle", "visibility: public\n", ""),
    )
    .write(
        "docs/domain/acme/policy/rules.md",
        &snippet(
            "policy",
            "visibility: public\neval: true\n",
            "\n## See also\n\n- acme/principle/care\n",
        )
        .replace(
            "# Sample — Policy\n",
            "# Sample — Policy\n\n## Required reads\n\n- acme/principle/care\n",
        ),
    )
    .write(
        "docs/domain/acme/procedure/work/overview.md",
        &snippet(
            "procedure",
            "role: worker\nactivation_trigger: When work arrives.\n\
                 parameters:\n  - name: slug\n    required: true\n\
",
            "",
        ),
    )
    .write(
        "docs/domain/acme/procedure/listen.md",
        &snippet(
            "procedure",
            "role: listener\nsubscription_home: project\nsubscriptions: ['acme.events.*']\n",
            "",
        ),
    )
    .write(
        "docs/domain/acme/index.yaml",
        "description: The acme way of working.\nskill: false\nexpanded: [acme/policy/rules]\n",
    )
    .write(
        "docs/project/spec/feature/thing.md",
        &snippet(
            "spec",
            "delivered_by: [build-thing]\n",
            // Read in a session, never compiled: a runtime value is fine.
            "\n<!-- @config: runtime.session_id -->\n",
        )
        .replace(
            "# Sample — Spec\n",
            "# Sample — Spec\n\n## Required reads\n\n- project/demo/design/shape\n- acme\n",
        ),
    )
    .write(
        "docs/project/design/shape.md",
        &snippet(
            "design",
            "",
            "\n<!-- planned:build-thing -->\nAdded.\n<!-- /planned:build-thing -->\n\n\
                 <!-- planned-change:rework-shape -->\nOld.\n<!-- change:rework-shape -->\nNew.\n\
                 <!-- /planned-change:rework-shape -->\n",
        )
        .replace(
            "# Sample — Design\n",
            "# Sample — Design\n\n## Required reads\n\n- acme/procedure/listen\n- acme/procedure/work/overview\n",
        ),
    )
    .write(
        "docs/project/design/shape.next-shape.md",
        &snippet("design", "", ""),
    )
    .write("docs/project/design/retired.md", &snippet("design", "", ""))
    .write("docs/project/design/retired.drop-it.md", "")
    .write(
        "docs/project/adr/0049-choice.md",
        "---\ndescription: A choice.\ndate: 2026-01-02\nnumber: 0049\n---\n\n# Choice — ADR\n\n\
             ## Context\n\n## Decision\n\n## Consequences\n",
    )
    .write(
        "docs/domain/acme/_drafts/notes.md",
        "no frontmatter at all\n",
    );
}

fn validate(env: &TestEnv, repo: &Repo, args: &[&str]) -> common::Run {
    env.capture(
        repo.path(),
        ["docs", "validate"].into_iter().chain(args.iter().copied()),
    )
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV1
#[test]
fn every_broken_snippet_is_reported_in_one_run_with_its_file_and_what_is_wrong() {
    let env = TestEnv::new();
    let repo = project(&env);
    repo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ncompany_repository: true\nmodules: {{todos: false}}\n"),
    );
    valid_tree(&repo);
    let clean = validate(&env, &repo, &[]);
    assert!(clean.success, "{}{}", clean.out, clean.err);
    assert!(clean.out.is_empty(), "{}", clean.out);
    repo.write(
        "docs/domain/acme/concept/bare.md",
        "---\nvisibility: public\n---\n\n# Bare — Concept\n\n## What\n\nx\n\n## Why\n\ny\n",
    );
    // Identity
    repo.write("docs/domain/acme/notes/idea.md", &snippet("concept", "", ""))
        .write("docs/domain/loose.md", &snippet("concept", "", ""))
        .write(
            "docs/domain/acme/policy/authored.md",
            &snippet("policy", "id: acme/policy/authored\ntype: policy\n", ""),
        )
        // Frontmatter
        .write(
            "docs/domain/acme/concept/fields.md",
            &snippet(
                "concept",
                "visibility: secret\neval: often\nrole: helper\n",
                "",
            ),
        )
        .write(
            "docs/domain/acme/procedure/both.md",
            &snippet(
                "procedure",
                "activation_trigger: Now.\nsubscription_home: project\nsubscriptions: ['a.*']\nparameters: [{name: x}]\n",
                "",
            ),
        )
        .write(
            "docs/project/adr/0001-choice.md",
            "---\ndescription: A choice.\n---\n\n# Choice — ADR\n\n## Context\n\n## Decision\n\n## Consequences\n",
        )
        .write(
            "docs/project/adr/0002-pending.md",
            "---\ndescription: Pending.\ndate: 2026-01-02\nnumber: 2\ndelivered_by: [later]\n---\n\n\
             # Pending — ADR\n\n## Context\n\n<!-- planned:later -->\nx\n<!-- /planned:later -->\n\n\
             ## Decision\n\n## Consequences\n",
        )
        .write("docs/project/adr/0002-pending.later.md", "")
        // Structure
        .write(
            "docs/domain/acme/principle/shape.md",
            "---\ndescription: Misshapen.\n---\n\nIntro first.\n\n# Shape — Concept\n\n## Principle\n\n\
             ## See also\n\n## Rationale\n\n## Implications\n\n## Extra\n",
        )
        // References
        .write(
            "docs/domain/acme/policy/refs.md",
            &snippet(
                "policy",
                "",
                "\nSee @~/.instrukt/docs/acme/principle/care.md inline.\n",
            )
            .replace(
                "# Sample — Policy\n",
                "# Sample — Policy\n\n## Rules\n\n## Required reads\n\n- acme/principle/missing\n",
            ),
        )
        // Pending
        .write(
            "docs/project/spec/pending.md",
            &snippet(
                "spec",
                "delivered_by: []\n",
                "\nInline <!-- planned:x --> marker.\n\n<!-- planned:Bad_Slug -->\nx\n<!-- /planned:Bad_Slug -->\n\n\
                 <!-- planned:a -->\n<!-- planned:b -->\n<!-- /planned:b -->\n<!-- /planned:a -->\n\n\
                 <!-- planned:open -->\nnever closed\n",
            ),
        )
        .write("docs/project/spec/pending.Not_A_Slug.md", &snippet("spec", "", ""))
        // Workflow flavor
        .write("docs/domain/acme/workflow/workflow.yaml", "roles: not-a-list\n")
        // Directives
        .write(
            "docs/domain/acme/concept/runs.md",
            &snippet("concept", "", "\n<!-- @exec: touch ran -->\n"),
        )
        .write(
            "docs/domain/acme/principle/session.md",
            &snippet("principle", "", "\n<!-- @config: runtime.session_id -->\n"),
        );
    // References against the direction, beside upward ones that pass.
    repo.write(
        "docs/system/index.yaml",
        "expanded: [system/principle/base]\nlisted: [system/concept/down]\n",
    )
    .write(
        "docs/system/principle/base.md",
        &snippet("principle", "", ""),
    )
    .write(
        "docs/domain/ops/index.yaml",
        "description: The ops way.\nexpanded: [ops/principle/far]\n",
    )
    .write(
        "docs/domain/ops/principle/far.md",
        &snippet("principle", "", ""),
    )
    // Against the direction: system -> a domain snippet and a domain by
    // name; a domain -> a project snippet and another domain's snippet,
    // linked, under See Also; the project -> another project.
    .write(
        "docs/system/concept/down.md",
        &referring(
            "concept",
            "- ops/principle/far\n- acme\n",
            "- system/principle/base\n",
        ),
    )
    .write(
        "docs/domain/acme/concept/across.md",
        &referring(
            "concept",
            "- project/demo/design/shape\n",
            "- [ops/principle/far](../../ops/principle/far.md)\n",
        ),
    )
    .write(
        "docs/project/concept/elsewhere.md",
        &referring(
            "concept",
            "- project/other/design/shape\n",
            "- system/principle/base\n",
        ),
    )
    // Upward: a domain -> system and itself; the project -> itself,
    // system and a domain.
    .write(
        "docs/domain/acme/concept/fine.md",
        &referring(
            "concept",
            "- system\n- acme/principle/care\n",
            "- system/principle/base\n",
        ),
    )
    .write(
        "docs/project/concept/home.md",
        &referring(
            "concept",
            "- project/demo/design/shape\n- system/principle/base\n- ops/principle/far\n",
            "- [project/demo/design/retired](../design/retired.md)\n",
        ),
    );
    repo.write(
        "docs/domain/portable/index.yaml",
        "description: Acme knowledge.\nexpanded: [portable/concept/root]\n",
    )
    .write(
        "docs/domain/portable/concept/root.md",
        &referring("concept", "- portable/concept/dependency\n", ""),
    )
    .write(
        "docs/domain/portable/concept/dependency.md",
        &referring(
            "concept",
            "- system/principle/base\n- portable/concept/absent\n",
            "",
        )
        .replace("## Why", "<!-- @config: missing.generic -->\n\n## Why"),
    )
    .write(
        "docs/domain/local/index.yaml",
        "description: Local knowledge.\nskill: false\nexpanded: [local/concept/work]\n",
    )
    .write(
        "docs/domain/local/concept/work.md",
        &referring("concept", "- system/principle/base\n", ""),
    );
    repo.write(
        "docs/project/concept/way.md",
        &referring("concept", "- project/demo/concept/dependency\n", ""),
    )
    .write(
        "docs/project/concept/dependency.md",
        &referring("concept", "- acme/principle/session\n", ""),
    )
    .write(
        "docs/project/index.yaml",
        &format!(
            "{}expanded: [project/demo/concept/way]\n",
            repo.read("docs/project/index.yaml")
        ),
    );
    repo.write(
        "docs/domain/acme/concept/shared.md",
        &snippet(
            "concept",
            "",
            "\n<!-- @include: docs/snippets/step.md -->\n",
        ),
    );
    repo.write(
        "docs/domain/acme/procedure/work/step.md",
        &snippet("procedure", "", ""),
    )
    .write(
        "docs/domain/acme/procedure/work/overview.md",
        &snippet(
            "procedure",
            "role: worker\nactivation_trigger: When work arrives.\n",
            "",
        )
        .replace(
            "# Sample — Procedure\n",
            "# Sample — Procedure\n\n## Required reads\n\n- acme/procedure/work/step\n",
        ),
    );
    let run = validate(&env, &repo, &[]);
    assert!(!run.success, "{}", run.err);
    insta::assert_snapshot!(run.out);
}

/// A snippet of `taxonomy` whose Required reads are `reads` and whose
/// See Also lists `see_also`.
fn referring(taxonomy: &str, reads: &str, see_also: &str) -> String {
    let title = format!(
        "# Sample — {}{}\n",
        taxonomy[..1].to_uppercase(),
        &taxonomy[1..]
    );
    snippet(taxonomy, "", &format!("\n## See also\n\n{see_also}"))
        .replace(&title, &format!("{title}\n## Required reads\n\n{reads}"))
}

#[test]
fn findings_print_as_a_json_list_with_file_code_and_value() {
    let env = TestEnv::new();
    let repo = project(&env);
    valid_tree(&repo);
    repo.write(
        "docs/domain/acme/concept/fields.md",
        &snippet("concept", "visibility: secret\n", ""),
    );
    let run = validate(&env, &repo, &["--json"]);
    assert!(!run.success, "{}", run.err);
    insta::assert_snapshot!("json_findings", run.out);
    let clean = env.git_repo("clean");
    // The valid tree names its project snippets as project `demo`'s.
    clean.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
        ),
    );
    valid_tree(&clean);
    let run = validate(&env, &clean, &["--json"]);
    assert!(run.success, "{}", run.err);
    insta::assert_snapshot!("json_clean", run.out);
}

#[test]
fn named_paths_limit_the_run_to_those_files_and_their_cross_snippet_checks() {
    let env = TestEnv::new();
    let repo = project(&env);
    valid_tree(&repo);
    repo.write(
        "docs/domain/acme/concept/one.md",
        &snippet("concept", "visibility: x\n", ""),
    )
    .write(
        "docs/domain/acme/concept/two.md",
        &snippet("concept", "visibility: y\n", ""),
    )
    .write(
        "docs/domain/acme/procedure/rival.md",
        &snippet("procedure", "role: worker\nactivation_trigger: Also.\n", ""),
    );
    let one = validate(&env, &repo, &["docs/domain/acme/concept/one.md"]);
    assert!(!one.success);
    insta::assert_snapshot!("scoped_one_file", one.out);
    // The rival shares a role with the work overview: naming either file
    // reports the collision on both.
    let rival = validate(&env, &repo, &["docs/domain/acme/procedure/rival.md"]);
    assert!(!rival.success);
    insta::assert_snapshot!("scoped_role_clash", rival.out);
    let untouched = validate(&env, &repo, &["docs/domain/acme/policy/rules.md"]);
    assert!(untouched.success);
    insta::assert_snapshot!("scoped_clean_file", untouched.out);
}

/// A project `flows` that publishes domain `crew`, whose workflow flavor
/// declares the roles `lead`, `reviewer` and `checker`.
fn publish_crew_flavor(env: &TestEnv) {
    let flows = env.git_repo("flows");
    flows
        .write(
            "instrukt.yaml",
            &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: flows\n"),
        )
        .write(
            "docs/domain/crew/workflow/workflow.yaml",
            "orchestrator: lead\nrequires: []\nroles: [lead, reviewer, checker]\n",
        )
        .write(
            "docs/domain/crew/procedure/lead.md",
            &snippet(
                "procedure",
                "role: lead\nactivation_trigger: When work is led.\n",
                "",
            ),
        )
        .write(
            "docs/domain/crew/procedure/review.md",
            &snippet(
                "procedure",
                "role: reviewer\nactivation_trigger: When work is reviewed.\n",
                "",
            ),
        );
    flows.commit("publish the crew flavor");
    env.run(flows.path(), ["sync"]).success();
}

#[test]
fn with_todos_on_a_procedure_role_the_selected_flavor_does_not_declare_is_reported() {
    let env = TestEnv::new();
    let repo = env.git_repo("demo");
    repo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: true}}\nworkflow: {{domain: crew}}\n"),
    )
    .write(
        "docs/domain/crew/workflow/workflow.yaml",
        "orchestrator: lead\nrequires: []\nroles: [lead, reviewer, checker]\n",
    )
    .write(
        "docs/domain/crew/procedure/lead.md",
        &snippet(
            "procedure",
            "role: lead\nactivation_trigger: When work is led.\n",
            "",
        ),
    )
    .write(
        "docs/domain/crew/procedure/review.md",
        &snippet(
            "procedure",
            "role: reviewer\nactivation_trigger: When work is reviewed.\n",
            "",
        ),
    )
    .write(
        "docs/domain/company/procedure/assistance.md",
        &snippet("procedure", "role: company-agent\n", ""),
    )
    .write(
        "docs/project/procedure/check.md",
        &snippet(
            "procedure",
            "role: checker\nactivation_trigger: When checking.\n",
            "",
        ),
    )
    .write(
        "docs/project/procedure/haunt.md",
        &snippet(
            "procedure",
            "role: haunter\nactivation_trigger: At night.\n",
            "",
        ),
    );
    let run = validate(&env, &repo, &[]);
    assert!(!run.success, "{}", run.err);
    insta::assert_snapshot!("undeclared_flavor_role", run.out);
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV4
#[test]
fn a_snippet_naming_another_by_its_path_is_reported_with_the_path() {
    let env = TestEnv::new();
    let repo = project(&env);
    valid_tree(&repo);
    repo.write(
        "docs/domain/acme/concept/paths.md",
        &snippet(
            "concept",
            "",
            "\nRead docs/domain/acme/principle/care.md first, or `docs/domain/acme/principle/care.md` \
             in code, which is fine.\n\n## See also\n\n- acme/principle/gone\n- acme/principle/care\n",
        )
        .replace(
            "# Sample — Concept\n",
            "# Sample — Concept\n\n## Required reads\n\n- @~/.instrukt/docs/acme/principle/care.md\n\
             - acme/principle/nothing\n- two words\n",
        ),
    );
    let run = validate(&env, &repo, &[]);
    assert!(!run.success, "{}", run.err);
    insta::assert_snapshot!("path_references", run.out);
}

// spec: project/instrukt/spec/feature/docs/position-index UC-PI1
#[test]
fn a_publisher_learns_everything_their_indexes_cannot_say_in_one_run() {
    // Bytes that are no text: a misplaced index is reported from its path
    // without being read.
    const NOT_TEXT: &[u8] = &[0xff, 0xfe, 0x00, 0x9f];
    let env = TestEnv::new();
    let repo = project(&env);
    valid_tree(&repo);
    // A company's repository validates by the same ordinary position rules.
    repo.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ncompany_repository: true\nmodules: {{todos: false}}\n"),
    )
    .write(
        "docs/system/principle/root.md",
        &snippet("principle", "", ""),
    )
    .write(
        "docs/system/policy/top.md",
        &snippet("policy", "", "").replace(
            "# Sample — Policy\n",
            "# Sample — Policy\n\n## Required reads\n\n- system/principle/root\n",
        ),
    )
    .write(
        "docs/system/spec/coming.md",
        &snippet("spec", "delivered_by: [build-coming]\n", ""),
    )
    .write(
        "docs/system/index.yaml",
        "expanded: [system/policy/top, system/spec/coming, system/policy/absent, acme/policy/rules]\n\
         listed: [system/principle/root, not an id]\n\
         agents:\n  claude: [system/policy/top]\n  cursor: [system/policy/top]\n  1invalid: [system/policy/top]\n\
         bundles: [x]\ncompression: invalid\nskill: true\n",
    )
    .write(
        "docs/domain/general/index.yaml",
        "description: Shared doctrine.\nskill: false\n",
    )
    .write(
        "docs/domain/acme/index.yaml",
        "agents: {}\nexpanded: [system/policy/top]\nlisted: [acme/procedure/listen, acme/procedure/work/overview]\ncompression: [baseline]\nskill: null\n",
    )
    .write(
        "docs/project/index.yaml",
        "description: The project.\nexpanded: project/demo/design/shape\ncompression: broad\nskill: false\n",
    )
    .write(
        "docs/domain/enabled/index.yaml",
        "description: Enabled domain.\nskill: true\n",
    )
    .write(
        "docs/domain/disabled/index.yaml",
        "description: Disabled domain.\nskill: false\n",
    )
    .write(
        "docs/domain/invalid-skill/index.yaml",
        "description: Invalid selection.\nskill: [false]\n",
    )
    .write("docs/domain/acme/policy/index.yaml", "listed: []\n");
    std::fs::write(repo.path().join("docs/index.yaml"), NOT_TEXT).unwrap();
    let run = validate(&env, &repo, &[]);
    assert!(!run.success, "{}", run.err);
    insta::assert_snapshot!("index_findings", run.out);
}

// spec: project/instrukt/spec/feature/docs/position-index UC-PI2
#[test]
fn a_publisher_is_told_a_domain_has_no_index_and_the_run_does_not_fail() {
    let env = TestEnv::new();
    let repo = project(&env);
    valid_tree(&repo);
    repo.write(
        "docs/domain/beta/concept/thing.md",
        &snippet("concept", "", ""),
    );
    let run = validate(&env, &repo, &[]);
    assert!(run.success, "{}{}", run.out, run.err);
    insta::assert_snapshot!("domain_without_index", run.out);
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV2
#[test]
fn a_required_read_another_required_read_already_brings_is_reported() {
    let env = TestEnv::new();
    let repo = project(&env);
    valid_tree(&repo);
    // `rules` already requires `care`; `overlap` requires both, and also
    // `listen`, which nothing else brings.
    repo.write(
        "docs/domain/acme/concept/overlap.md",
        &snippet("concept", "", "").replace(
            "# Sample — Concept\n",
            "# Sample — Concept\n\n## Required reads\n\n- [acme/principle/care](../principle/care.md)\n\
             - [acme/policy/rules](../policy/rules.md)\n- acme/procedure/listen\n",
        ),
    )
    .write(
        "docs/domain/acme/index.yaml",
        "description: The acme way of working.\nexpanded: [acme/policy/rules]\n\
         listed: [acme/concept/overlap]\n",
    );
    let run = validate(&env, &repo, &[]);
    assert!(!run.success, "{}", run.err);
    insta::assert_snapshot!("required_read_implied", run.out);
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV3
#[test]
fn a_snippet_nothing_names_is_a_notice_that_does_not_fail_the_run() {
    let env = TestEnv::new();
    let repo = env.git_repo("company-acme");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n"
        ),
    )
    .write(
        "company.yaml",
        &format!(
            "schema_version: {}\ncompany: acme\nprocedures:\n  evening-round:\n    procedure: project/company-acme/procedure/evening-round\n    schedule: '0 19 * * *'\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .write("docs/project/index.yaml", "listed: []\n")
    .write(
        "docs/domain/erpnext/index.yaml",
        "description: ERPNext routines.\nskill: false\n",
    )
    .write(
        "docs/domain/erpnext/procedure/shared-round.md",
        &snippet("procedure", "default_schedule: '0 19 * * *'\n", ""),
    )
    .write(
        "docs/project/procedure/evening-round.md",
        &snippet("procedure", "visibility: local\n", ""),
    )
    .write(
        "docs/project/concept/orphan.md",
        &snippet("concept", "", ""),
    );
    let run = validate(&env, &repo, &[]);
    assert!(run.success, "{}", run.err);
    insta::assert_snapshot!("unreferenced_snippet", run.out);
}

/// Replace the rules snippet with a linked required read and soft references.
fn linked_rules(repo: &Repo, read: &str, see_also: &str) {
    repo.write(
        "docs/domain/acme/policy/rules.md",
        &snippet("policy", "", &format!("\n## See Also\n\n{see_also}\n")).replace(
            "# Sample — Policy\n",
            &format!("# Sample — Policy\n\n## Required reads\n\n- {read}\n"),
        ),
    );
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV5
#[test]
fn stale_and_invalid_reference_links_are_reported_until_corrected() {
    let env = TestEnv::new();
    let repo = project(&env);
    valid_tree(&repo);
    let other = env.instrukt_home().join("docs/general/principle");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("elsewhere.md"), "published elsewhere\n").unwrap();
    let outside = env.path("outside.md");
    std::fs::write(&outside, snippet("principle", "", "")).unwrap();
    linked_rules(
        &repo,
        "[acme/principle/care](../principle/old-care.md)",
        "- [Care](../principle/care.md)\n\
         - [general/principle/elsewhere](../principle/care.md)\n\
         - [acme/principle/care](../../../../../outside.md)",
    );
    let run = validate(&env, &repo, &[]);
    assert!(!run.success, "{}", run.err);
    insta::assert_snapshot!("linked_reference_moved", run.out);

    linked_rules(
        &repo,
        "[acme/principle/care](../principle/care.md)",
        "- [acme/procedure/listen](../procedure/listen.md)\n- general/principle/elsewhere",
    );
    let run = validate(&env, &repo, &[]);
    assert!(run.success, "{}{}", run.out, run.err);
    insta::assert_snapshot!("linked_references_valid", run.out);
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV6
#[test]
fn independent_subscriptions_allow_roles_outside_the_workflow() {
    let env = TestEnv::new();
    publish_crew_flavor(&env);
    let repo = env.git_repo("demo");
    repo.write(
        "instrukt.yaml",
        "schema_version: 9\nproject: demo\nmodules: {todos: true}\nworkflow: {domain: crew}\n",
    );
    for (name, role) in [
        ("explicit", "role: custom-handler\n"),
        ("implicit", ""),
        ("second-default", ""),
    ] {
        repo.write(
            &format!("docs/project/procedure/{name}.md"),
            &snippet(
                "procedure",
                &format!("{role}subscriptions: ['runner.*']\nsubscription_home: project\n"),
                "",
            ),
        );
    }
    let run = validate(&env, &repo, &[]);
    assert!(run.success, "{}{}", run.out, run.err);
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV7
#[test]
fn pending_docs_validate_without_a_todo_store_and_without_writing_home_state() {
    let empty_env = TestEnv::new();
    let repo = empty_env.git_repo("demo");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: true}}\nworkflow: {{domain: crew}}\ngithub: {{repository: acme/demo}}\n"
        ),
    )
    .write(
        "docs/domain/crew/workflow/workflow.yaml",
        "orchestrator: lead\nrequires: []\nroles: [lead, reviewer, checker]\n",
    )
    .write(
        "docs/domain/crew/procedure/lead.md",
        &snippet("procedure", "role: lead\n", ""),
    )
    .write(
        "docs/domain/crew/procedure/review.md",
        &snippet("procedure", "role: reviewer\n", ""),
    )
    .write(
        "docs/domain/crew/index.yaml",
        "description: The crew workflow.\nlisted: [crew/procedure/lead, crew/procedure/review]\n",
    )
    .write(
        "docs/project/procedure/check.md",
        &snippet("procedure", "role: checker\n", ""),
    )
    .write(
        "docs/project/index.yaml",
        "listed: [project/demo/procedure/check, project/demo/spec/live]\n",
    )
    .write(
        "docs/project/spec/live.md",
        &snippet(
            "spec",
            "",
            "\n<!-- planned:plan-work -->\nAdded by plan-work.\n<!-- /planned:plan-work -->\n\n\
             <!-- planned-change:plan-work -->\nCurrent.\n<!-- change:plan-work -->\nReplaced.\n\
             <!-- /planned-change:plan-work -->\n",
        ),
    )
    .write(
        "docs/project/spec/fresh.md",
        &snippet("spec", "delivered_by: [plan-work]\n", ""),
    );

    let db_path = empty_env.instrukt_home().join("state/instrukt.db");
    let lock_path = empty_env.instrukt_home().join("state/writer.lock");

    // Clause 1: --no-todo-lookup validates pending markers in an isolated empty home
    // without creating state files, while still enforcing slug form, marker structure
    // and workflow roles.
    let clean = validate(&empty_env, &repo, &["--no-todo-lookup"]);
    assert!(clean.success, "{}{}", clean.out, clean.err);
    assert!(clean.out.is_empty(), "{}", clean.out);
    assert!(!db_path.exists());
    assert!(!lock_path.exists());

    repo.write(
        "docs/project/procedure/check.md",
        &snippet("procedure", "role: haunter\n", ""),
    )
    .write(
        "docs/project/concept/bad.md",
        &snippet(
            "concept",
            "",
            "\n<!-- planned:Bad_Slug -->\nBad slug and unbalanced marker.\n",
        ),
    );
    let structural = validate(&empty_env, &repo, &["--no-todo-lookup"]);
    assert!(!structural.success, "{}", structural.err);
    insta::assert_snapshot!("no_todo_lookup_structural_findings", structural.out);
    assert!(!db_path.exists());
    assert!(!lock_path.exists());

    // Restore valid docs before Clause 2.
    std::fs::remove_file(repo.path().join("docs/project/concept/bad.md")).unwrap();
    repo.write(
        "docs/project/procedure/check.md",
        &snippet("procedure", "role: checker\n", ""),
    );

    // Clause 2: default docs validate (without --no-todo-lookup) against the empty home
    // reports the unavailable todo lookup and leaves neither state DB nor writer lock.
    let unavailable = validate(&empty_env, &repo, &[]);
    assert!(!unavailable.success, "{}", unavailable.out);
    assert!(unavailable.out.is_empty(), "{}", unavailable.out);
    insta::assert_snapshot!("todo_lookup_unavailable_empty_home", unavailable.err);
    assert!(!db_path.exists());
    assert!(!lock_path.exists());

    // Clause 3: default docs validate, run from an agent session, against a home whose
    // state database records the todo in an older release's schema succeeds while
    // writer.lock is held, and leaves the database file, its schema version and its
    // absent sidecars exactly as found: no migration, no purge, no lock.
    let mut work = crate::fixtures::work::Project::new();
    publish_crew_flavor(&work.env);
    work.repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nboard: acme/1\nmodules:\n  todos: true\nworkflow:\n  domain: crew\ngithub:\n  repository: {}\n",
            crate::fixtures::work::REPOSITORY
        ),
    );
    let state = work.env.instrukt_home().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let work_db = state.join("instrukt.db");
    let sidecars =
        ["-wal", "-shm", "-journal"].map(|side| state.join(format!("instrukt.db{side}")));
    for file in std::iter::once(&work_db).chain(&sidecars) {
        if file.exists() {
            std::fs::remove_file(file).unwrap();
        }
    }
    let stored_version = || -> u32 {
        instrukt_core::state_db::rusqlite::Connection::open(&work_db)
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    };
    {
        let home = instrukt_core::home::Home::at_user_home(work.env.home().to_path_buf());
        let db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.conn().execute_batch(
            "INSERT INTO todos(id,project,slug,kind,status,created_at,created_by,revision,catch_up,sequence,removed_at) VALUES
             ('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','demo','plan-work','change','active','2026-11-20T00:00:00Z','{\"person\":\"Test Developer\"}',1,'once',1,NULL),
             ('bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb','demo','expired-work','change','removed','2026-11-20T00:00:00Z','{\"person\":\"Test Developer\"}',2,'once',2,'2020-01-01T00:00:00Z');",
        )
        .unwrap();
    }
    let version = stored_version();
    let bytes = std::fs::read(&work_db).unwrap();
    // The command runs as an agent session, so admission resolves its caller.
    work.env.set_env("T3CODE_THREAD_ID", "validating-session");

    work.repo
        .write(
            "docs/project/index.yaml",
            "listed: [project/demo/spec/live]\n",
        )
        .write(
            "docs/project/spec/live.md",
            &snippet(
                "spec",
                "",
                "\n<!-- planned:plan-work -->\nAdded by plan-work.\n<!-- /planned:plan-work -->\n\n\
                 <!-- planned-change:plan-work -->\nCurrent.\n<!-- change:plan-work -->\nReplaced.\n\
                 <!-- /planned-change:plan-work -->\n",
            ),
        )
        .write(
            "docs/project/spec/fresh.md",
            &snippet("spec", "delivered_by: [plan-work]\n", ""),
        );

    let lock = instrukt_core::fsx::LockGuard::acquire(
        &work.env.instrukt_home().join("state/writer.lock"),
        std::time::Duration::from_secs(2),
    )
    .unwrap();
    let backed = validate(&work.env, &work.repo, &[]);
    assert!(backed.success, "{}{}", backed.out, backed.err);
    assert!(backed.out.is_empty(), "{}", backed.out);
    drop(lock);

    assert_eq!(stored_version(), version);
    assert!(
        std::fs::read(&work_db).unwrap() == bytes,
        "validation changed the state database file"
    );
    for sidecar in &sidecars {
        assert!(!sidecar.exists(), "{}", sidecar.display());
    }
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV9
#[test]
fn visibility_levels_and_required_read_closure_are_enforced() {
    let env = TestEnv::new();
    let repo = project(&env);
    let with_reads = |taxonomy: &str, extra: &str, reads: &str| {
        let title = format!(
            "# Sample — {}{}\n",
            taxonomy[..1].to_uppercase(),
            &taxonomy[1..]
        );
        snippet(taxonomy, extra, "")
            .replace(&title, &format!("{title}\n## Required reads\n\n{reads}"))
    };
    repo.write(
        "docs/domain/acme/index.yaml",
        "description: The acme way.\nskill: false\nlisted:\n  - acme/principle/loc-base\n  - acme/policy/loc-ok\n  - acme/policy/int-ok\n  - acme/policy/pub-ok\n",
    )
    .write(
        "docs/domain/acme/principle/pub-base.md",
        &snippet("principle", "visibility: public\n", ""),
    )
    .write(
        "docs/domain/acme/principle/int-omitted.md",
        &snippet("principle", "", ""),
    )
    .write(
        "docs/domain/acme/principle/int-explicit.md",
        &snippet("principle", "visibility: internal\n", ""),
    )
    .write(
        "docs/domain/acme/principle/loc-base.md",
        &snippet("principle", "visibility: local\n", ""),
    )
    .write(
        "docs/domain/acme/policy/loc-ok.md",
        &with_reads(
            "policy",
            "visibility: local\n",
            "- acme/principle/int-omitted\n- acme/principle/pub-base\n",
        ),
    )
    .write(
        "docs/domain/acme/policy/int-ok.md",
        &with_reads(
            "policy",
            "visibility: internal\n",
            "- acme/principle/int-explicit\n- acme/principle/pub-base\n",
        ),
    )
    .write(
        "docs/domain/acme/policy/pub-ok.md",
        &with_reads("policy", "visibility: public\n", "- acme/principle/pub-base\n"),
    );

    let clean = validate(&env, &repo, &[]);
    assert!(clean.success, "{}{}", clean.out, clean.err);
    assert!(clean.out.is_empty(), "{}", clean.out);

    // Narrower-visibility required reads (direct and via bare-domain expansion)
    // and an unrecognized visibility value all fail validation.
    repo.write(
        "docs/domain/narrow/index.yaml",
        "description: Narrow domain.\nskill: false\nexpanded: [narrow/principle/only-local]\n",
    )
    .write(
        "docs/domain/narrow/principle/only-local.md",
        &snippet("principle", "visibility: local\n", ""),
    )
    .write(
        "docs/domain/acme/policy/pub-bad.md",
        &with_reads(
            "policy",
            "visibility: public\n",
            "- acme/principle/int-omitted\n- acme/principle/loc-base\n",
        ),
    )
    .write(
        "docs/domain/acme/policy/int-bad.md",
        &with_reads(
            "policy",
            "visibility: internal\n",
            "- acme/principle/loc-base\n",
        ),
    )
    .write(
        "docs/project/spec/int-domain-bad.md",
        &with_reads("spec", "", "- narrow\n"),
    )
    .write(
        "docs/project/spec/pub-domain-bad.md",
        &with_reads("spec", "visibility: public\n", "- narrow\n"),
    )
    .write(
        "docs/domain/acme/concept/bad-vis.md",
        &snippet("concept", "visibility: restricted\n", ""),
    )
    .write(
        "docs/project/index.yaml",
        "listed:\n  - project/demo/spec/int-domain-bad\n  - project/demo/spec/pub-domain-bad\n",
    );

    let failed = validate(&env, &repo, &[]);
    assert!(!failed.success, "{}", failed.err);
    insta::assert_snapshot!("visibility_gating_and_closure_findings", failed.out);
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV10
#[test]
fn advisory_default_schedule_and_catch_up_are_validated_on_procedures() {
    let env = TestEnv::new();
    let repo = project(&env);

    repo.write(
        "docs/domain/erpnext/index.yaml",
        "description: ERPNext routines.\nskill: false\nlisted:\n  - erpnext/procedure/weekly-nudge\n",
    )
    .write(
        "docs/domain/erpnext/procedure/weekly-nudge.md",
        &snippet(
            "procedure",
            "default_schedule: '0 14 * * 5'\ndefault_catch_up: skip\n",
            "",
        ),
    )
    .write(
        "docs/project/index.yaml",
        "listed: []\n",
    )
    .write(
        "docs/project/procedure/triggered-with-default.md",
        &snippet(
            "procedure",
            "activation_trigger: When an admin asks for a check.\ndefault_schedule: '30 9 * * 1'\n",
            "",
        ),
    );

    let clean = validate(&env, &repo, &[]);
    assert!(clean.success, "{}{}", clean.out, clean.err);
    assert!(
        clean.out.lines().all(|line| line.starts_with("notice: ")),
        "{}",
        clean.out
    );

    // Misplaced or malformed advisory schedule defaults all fail validation.
    repo.write(
        "docs/system/procedure/sys-bad.md",
        &snippet("procedure", "default_schedule: '0 9 * * 1'\n", ""),
    )
    .write(
        "docs/domain/erpnext/concept/non-proc-bad.md",
        &snippet("concept", "default_schedule: '0 9 * * 1'\n", ""),
    )
    .write(
        "docs/domain/erpnext/procedure/orphan-catch-up.md",
        &snippet("procedure", "default_catch_up: once\n", ""),
    )
    .write(
        "docs/domain/erpnext/procedure/bad-cron.md",
        &snippet("procedure", "default_schedule: '60 9 * * 1'\n", ""),
    )
    .write(
        "docs/domain/erpnext/procedure/bad-catch-up.md",
        &snippet(
            "procedure",
            "default_schedule: '0 9 * * 1'\ndefault_catch_up: always\n",
            "",
        ),
    );

    let failed = validate(&env, &repo, &[]);
    assert!(!failed.success, "{}", failed.err);
    assert!(
        failed
            .out
            .contains("docs/system/procedure/sys-bad.md: frontmatter-default-schedule-misplaced"),
        "{}",
        failed.out
    );
    assert!(
        failed.out.contains(
            "docs/domain/erpnext/concept/non-proc-bad.md: frontmatter-procedure-field-misplaced"
        ),
        "{}",
        failed.out
    );
    assert!(
        failed.out.contains(
            "docs/domain/erpnext/procedure/orphan-catch-up.md: frontmatter-default-schedule-misplaced"
        ),
        "{}",
        failed.out
    );
    assert!(
        failed.out.contains(
            "docs/domain/erpnext/procedure/bad-cron.md: frontmatter-default-schedule-invalid"
        ),
        "{}",
        failed.out
    );
    assert!(
        failed.out.contains(
            "docs/domain/erpnext/procedure/bad-catch-up.md: frontmatter-default-catch-up-invalid"
        ),
        "{}",
        failed.out
    );
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV11
#[test]
fn advisory_default_subscriptions_are_validated_on_procedures() {
    let env = TestEnv::new();
    let repo = project(&env);

    repo.write(
        "docs/domain/erpnext/index.yaml",
        "description: ERPNext routines.\nskill: false\nlisted:\n  - erpnext/procedure/on-invoice\n  - erpnext/procedure/hybrid-sync\n",
    )
    .write(
        "docs/domain/erpnext/procedure/on-invoice.md",
        &snippet(
            "procedure",
            "default_subscriptions:\n  - erpnext.invoice.*\n  - erpnext.payment.received\n",
            "",
        ),
    )
    .write(
        "docs/domain/erpnext/procedure/hybrid-sync.md",
        &snippet(
            "procedure",
            "default_schedule: '0 9 * * 1'\ndefault_catch_up: once\ndefault_subscriptions:\n  - erpnext.sales_order.*\n",
            "",
        ),
    )
    .write("docs/project/index.yaml", "listed: []\n")
    .write(
        "docs/project/procedure/triggered-with-default-subs.md",
        &snippet(
            "procedure",
            "activation_trigger: When an invoice alert fires.\ndefault_subscriptions:\n  - '*'\n",
            "",
        ),
    );

    let clean = validate(&env, &repo, &[]);
    assert!(clean.success, "{}{}", clean.out, clean.err);
    assert!(
        clean.out.lines().all(|line| line.starts_with("notice: ")),
        "{}",
        clean.out
    );

    // Misplaced or malformed advisory subscription defaults all fail validation.
    repo.write(
        "docs/system/procedure/sys-subs-bad.md",
        &snippet("procedure", "default_subscriptions: ['erpnext.*']\n", ""),
    )
    .write(
        "docs/domain/erpnext/concept/non-proc-subs-bad.md",
        &snippet("concept", "default_subscriptions: ['erpnext.*']\n", ""),
    )
    .write(
        "docs/domain/erpnext/procedure/empty-subs.md",
        &snippet("procedure", "default_subscriptions: []\n", ""),
    )
    .write(
        "docs/domain/erpnext/procedure/bad-pattern-subs.md",
        &snippet("procedure", "default_subscriptions: ['a*b']\n", ""),
    );

    let failed = validate(&env, &repo, &[]);
    assert!(!failed.success, "{}", failed.err);
    assert!(
        failed.out.contains(
            "docs/system/procedure/sys-subs-bad.md: frontmatter-default-subscriptions-misplaced"
        ),
        "{}",
        failed.out
    );
    assert!(
        failed.out.contains(
            "docs/domain/erpnext/concept/non-proc-subs-bad.md: frontmatter-procedure-field-misplaced"
        ),
        "{}",
        failed.out
    );
    assert!(
        failed.out.contains(
            "docs/domain/erpnext/procedure/empty-subs.md: frontmatter-default-subscriptions-invalid"
        ),
        "{}",
        failed.out
    );
    assert!(
        failed.out.contains(
            "docs/domain/erpnext/procedure/bad-pattern-subs.md: frontmatter-default-subscriptions-invalid"
        ),
        "{}",
        failed.out
    );
}

// spec: project/instrukt/spec/feature/docs/snippet-validation UC-SV12
#[test]
fn jailed_procedure_declarations_are_validated_before_publication() {
    let env = TestEnv::new();
    let repo = project(&env);

    repo.write(
        "docs/domain/helpdesk/index.yaml",
        "description: Public help desk.\nskill: false\nlisted:\n  - helpdesk/procedure/public-support\n",
    )
    .write(
        "docs/domain/helpdesk/procedure/public-support.md",
        &snippet(
            "procedure",
            "jail:\n  tools:\n    - docs: index\n    - docs: get\n    - mcp:\n        server: erpnext\n        tool: get_order_status\n    - cli: shipment-status\n",
            "",
        ),
    )
    .write("docs/project/index.yaml", "listed: []\n")
    .write(
        "docs/project/procedure/company-portal.md",
        &snippet(
            "procedure",
            "jail:\n  tools:\n    - docs: get\n",
            "",
        ),
    );

    let clean = validate(&env, &repo, &[]);
    assert!(clean.success, "{}{}", clean.out, clean.err);
    assert!(
        clean.out.lines().all(|line| line.starts_with("notice: ")),
        "{}",
        clean.out
    );

    // Non-procedure snippet, docs/system/ placement, empty tool list, malformed entries all fail.
    repo.write(
        "docs/domain/helpdesk/policy/non-proc-jail.md",
        &snippet("policy", "jail:\n  tools:\n    - docs: get\n", ""),
    )
    .write(
        "docs/system/procedure/sys-jail.md",
        &snippet("procedure", "jail:\n  tools:\n    - docs: get\n", ""),
    )
    .write(
        "docs/domain/helpdesk/procedure/empty-tools.md",
        &snippet("procedure", "jail:\n  tools: []\n", ""),
    )
    .write(
        "docs/domain/helpdesk/procedure/bad-tool.md",
        &snippet("procedure", "jail:\n  tools:\n    - bash: ls\n", ""),
    )
    .write(
        "docs/domain/helpdesk/procedure/wildcard-mcp.md",
        &snippet(
            "procedure",
            "jail:\n  tools:\n    - mcp:\n        server: erpnext\n        tool: 'order*'\n",
            "",
        ),
    );

    let failed = validate(&env, &repo, &[]);
    assert!(!failed.success, "{}", failed.err);
    assert!(
        failed.out.contains(
            "docs/domain/helpdesk/policy/non-proc-jail.md: frontmatter-procedure-field-misplaced: jail"
        ),
        "{}",
        failed.out
    );
    assert!(
        failed
            .out
            .contains("docs/system/procedure/sys-jail.md: frontmatter-jail-misplaced"),
        "{}",
        failed.out
    );
    assert!(
        failed
            .out
            .contains("docs/domain/helpdesk/procedure/empty-tools.md: frontmatter-jail-invalid"),
        "{}",
        failed.out
    );
    assert!(
        failed
            .out
            .contains("docs/domain/helpdesk/procedure/bad-tool.md: frontmatter-jail-invalid"),
        "{}",
        failed.out
    );
    assert!(
        failed
            .out
            .contains("docs/domain/helpdesk/procedure/wildcard-mcp.md: frontmatter-jail-invalid"),
        "{}",
        failed.out
    );
}
