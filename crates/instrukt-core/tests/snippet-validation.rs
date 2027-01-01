//! File-backed validation outcomes independent of CLI rendering.

use std::path::Path;

use instrukt_connector::{Declaration, Field, Rule, Transport};
use instrukt_core::config::{
    COMPANY_SCHEMA_VERSION, GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION,
    install_connector_declarations,
};
use instrukt_core::docs::{FindingCode, NoticeCode, Validation, ValidationRequest, validate};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::interfaces::CoreWiring;

fn write(root: &Path, relative: &str, text: &str) -> std::io::Result<()> {
    let file = root.join(relative);
    fsx::create_dir_all(file.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
    fsx::write(file, text)
}

fn inspect(repo: &Path, home: &Home) -> Result<Validation, instrukt_core::docs::DocsError> {
    validate(&ValidationRequest {
        repo_root: repo,
        home,
        paths: &[],
        wiring: &CoreWiring::default(),
    })
}

#[test]
fn references_to_domains_published_elsewhere_resolve_through_the_home()
-> Result<(), Box<dyn std::error::Error>> {
    let repo = fsx::temp_dir(&tempfile::Builder::new())?;
    let user_home = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(user_home.path().to_path_buf());
    write(
        home.root(),
        "instrukt.yaml",
        &format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"),
    )?;
    write(
        repo.path(),
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
        ),
    )?;
    write(
        home.root(),
        "docs/general/principle/stewardship.md",
        "published elsewhere\n",
    )?;
    let borrowing = "docs/project/concept/borrowing.md";
    write(
        repo.path(),
        borrowing,
        "---\ndescription: Borrowing.\n---\n# Borrowing — Concept\n\n## Required reads\n\n- general/principle/stewardship\n\n## What\n\n## Why\n",
    )?;
    assert!(inspect(repo.path(), &home)?.findings.is_empty());
    write(
        repo.path(),
        borrowing,
        "---\ndescription: Borrowing.\n---\n# Borrowing — Concept\n\n## Required reads\n\n- general/principle/stewardship\n- general/principle/absent\n- general\n- nowhere\n\n## What\n\n## Why\n",
    )?;
    let validation = inspect(repo.path(), &home)?;
    assert_eq!(
        validation
            .findings
            .iter()
            .map(|f| f.code)
            .collect::<Vec<_>>(),
        [
            FindingCode::ReferenceUnresolved,
            FindingCode::ReferenceDomainWithoutIndex,
            FindingCode::ReferenceDomainUnpublished,
        ]
    );
    assert!(
        validation
            .findings
            .iter()
            .all(|f| f.path == Path::new(borrowing))
    );
    Ok(())
}

#[test]
fn local_snippets_in_a_repository_without_a_project_have_no_identity()
-> Result<(), Box<dyn std::error::Error>> {
    let repo = fsx::temp_dir(&tempfile::Builder::new())?;
    let user_home = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(user_home.path().to_path_buf());
    let file = "docs/project/spec/x.md";
    write(
        repo.path(),
        file,
        "---\ndescription: A spec.\n---\n# X — Spec\n\n## What it is\n\n## Canonical fields\n",
    )?;
    let validation = inspect(repo.path(), &home)?;
    assert_eq!(validation.findings.len(), 1);
    assert_eq!(validation.findings[0].code, FindingCode::UndeclaredProject);
    assert_eq!(validation.findings[0].path, Path::new(file));
    write(
        repo.path(),
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
        ),
    )?;
    assert!(inspect(repo.path(), &home)?.findings.is_empty());
    Ok(())
}

fn validation_project(root: &Path) -> std::io::Result<()> {
    write(
        root,
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
        ),
    )?;
    write(
        root,
        "docs/project/index.yaml",
        "listed: [project/demo/concept/leaf]\n",
    )
}

fn concept(root: &Path, file: &str, reads: &str) -> std::io::Result<()> {
    let reads = if reads.is_empty() {
        String::new()
    } else {
        format!("## Required reads\n\n{reads}\n")
    };
    write(
        root,
        file,
        &format!(
            "---\ndescription: A concept.\n---\n# Sample — Concept\n\n{reads}## What\n\n## Why\n"
        ),
    )
}

#[test]
fn a_required_domain_is_redundant_only_if_its_entire_expansion_is_brought()
-> Result<(), Box<dyn std::error::Error>> {
    let repo = fsx::temp_dir(&tempfile::Builder::new())?;
    let user_home = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(user_home.path().to_path_buf());
    let root = repo.path();
    validation_project(root)?;
    write(
        root,
        "docs/domain/ops/index.yaml",
        "description: Operations.\nskill: false\nexpanded: [ops/concept/operations]\n",
    )?;
    concept(
        root,
        "docs/domain/ops/concept/operations.md",
        "- ops/concept/base\n",
    )?;
    concept(root, "docs/domain/ops/concept/base.md", "")?;
    concept(
        root,
        "docs/project/concept/overview.md",
        "- ops/concept/operations\n",
    )?;
    let leaf = "docs/project/concept/leaf.md";
    concept(root, leaf, "- project/demo/concept/overview\n- ops\n")?;
    let validation = inspect(root, &home)?;
    assert_eq!(validation.findings.len(), 1);
    assert_eq!(
        validation.findings[0].code,
        FindingCode::RequiredReadImplied
    );
    assert_eq!(validation.findings[0].path, Path::new(leaf));

    concept(root, "docs/domain/ops/concept/independent.md", "")?;
    write(
        root,
        "docs/domain/ops/index.yaml",
        "description: Operations.\nskill: false\nexpanded: [ops/concept/operations, ops/concept/independent]\n",
    )?;
    assert!(inspect(root, &home)?.findings.is_empty());
    Ok(())
}

#[test]
fn a_domain_required_through_an_overview_is_redundant() -> Result<(), Box<dyn std::error::Error>> {
    let repo = fsx::temp_dir(&tempfile::Builder::new())?;
    let user_home = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(user_home.path().to_path_buf());
    let root = repo.path();
    validation_project(root)?;
    write(
        root,
        "docs/domain/ops/index.yaml",
        "description: Operations.\nskill: false\nexpanded: [ops/concept/operations]\n",
    )?;
    concept(root, "docs/domain/ops/concept/operations.md", "")?;
    concept(root, "docs/project/concept/overview.md", "- ops\n")?;
    let leaf = "docs/project/concept/leaf.md";
    concept(root, leaf, "- project/demo/concept/overview\n- ops\n")?;
    let validation = inspect(root, &home)?;
    assert_eq!(validation.findings.len(), 1);
    assert_eq!(
        validation.findings[0].code,
        FindingCode::RequiredReadImplied
    );
    assert_eq!(validation.findings[0].path, Path::new(leaf));
    Ok(())
}

#[test]
fn a_published_required_read_keeps_a_local_snippet_discoverable()
-> Result<(), Box<dyn std::error::Error>> {
    let repo = fsx::temp_dir(&tempfile::Builder::new())?;
    let user_home = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(user_home.path().to_path_buf());
    let root = repo.path();
    write(
        root,
        "docs/domain/acme/index.yaml",
        "description: Acme.\nskill: false\n",
    )?;
    concept(root, "docs/domain/acme/concept/borrowed.md", "")?;
    concept(
        home.root(),
        "docs/crew/concept/uses.md",
        "- acme/concept/borrowed\n",
    )?;
    let validation = inspect(root, &home)?;
    assert!(validation.findings.is_empty());
    assert!(validation.notices.is_empty());
    Ok(())
}

#[test]
fn a_reference_link_to_an_existing_file_of_another_id_is_invalid()
-> Result<(), Box<dyn std::error::Error>> {
    let repo = fsx::temp_dir(&tempfile::Builder::new())?;
    let user_home = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(user_home.path().to_path_buf());
    let root = repo.path();
    validation_project(root)?;
    concept(root, "docs/project/concept/target.md", "")?;
    concept(root, "docs/project/concept/other.md", "")?;
    let leaf = "docs/project/concept/leaf.md";
    concept(root, leaf, "- [project/demo/concept/target](other.md)\n")?;
    let validation = inspect(root, &home)?;
    assert_eq!(validation.findings.len(), 1);
    assert_eq!(
        validation.findings[0].code,
        FindingCode::ReferenceLinkTarget
    );
    assert_eq!(validation.findings[0].path, Path::new(leaf));
    Ok(())
}

#[test]
fn a_reference_link_through_a_symlink_outside_the_tree_is_invalid()
-> Result<(), Box<dyn std::error::Error>> {
    let repo = fsx::temp_dir(&tempfile::Builder::new())?;
    let user_home = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(user_home.path().to_path_buf());
    let root = repo.path();
    validation_project(root)?;
    concept(root, "docs/project/concept/target.md", "")?;
    concept(user_home.path(), "outside.md", "")?;
    fsx::symlink(
        user_home.path().join("outside.md"),
        root.join("docs/project/concept/escape.md"),
    )?;
    let leaf = "docs/project/concept/leaf.md";
    concept(root, leaf, "- [project/demo/concept/target](escape.md)\n")?;
    let validation = validate(&ValidationRequest {
        repo_root: root,
        home: &home,
        paths: &[leaf.into()],
        wiring: &CoreWiring::default(),
    })?;
    assert_eq!(validation.findings.len(), 1);
    assert_eq!(
        validation.findings[0].code,
        FindingCode::ReferenceLinkTarget
    );
    assert_eq!(validation.findings[0].path, Path::new(leaf));
    Ok(())
}

fn procedure_doc(front: &str, reads: &str) -> String {
    let reads = if reads.is_empty() {
        String::new()
    } else {
        format!("## Required reads\n\n{reads}\n")
    };
    format!(
        "---\ndescription: A procedure.\n{front}---\n# Sample — Procedure\n\n{reads}## Goal\n\n## Preconditions\n\n## Steps\n\n## Outputs\n\n## Recovery\n"
    )
}

fn install_connector_fixture() {
    static SLACK_DECL: Declaration = Declaration {
        key: "slack",
        transport: Transport::Connection,
        message_chars: 12_000,
        setup: "Create the Slack app.",
        manifest: None,
        fields: &[
            Field {
                name: "app_token",
                rule: Rule::SecretReference {
                    required: true,
                    source: "Slack app token",
                },
            },
            Field {
                name: "bot_token",
                rule: Rule::SecretReference {
                    required: true,
                    source: "Slack bot token",
                },
            },
        ],
    };
    static DECLS: [&Declaration; 1] = [&SLACK_DECL];
    install_connector_declarations(&DECLS);
}

#[test]
fn company_configured_project_procedures_are_excluded_from_unreferenced_notices()
-> Result<(), Box<dyn std::error::Error>> {
    install_connector_fixture();
    let repo = fsx::temp_dir(&tempfile::Builder::new())?;
    let user_home = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(user_home.path().to_path_buf());
    let root = repo.path();

    write(
        root,
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n"
        ),
    )?;
    write(root, "docs/project/index.yaml", "listed: []\n")?;
    write(
        root,
        "company.yaml",
        &format!(
            r#"schema_version: {COMPANY_SCHEMA_VERSION}
company: acme
procedures:
  ask-about-the-day:
    procedure: project/company-acme/procedure/ask-about-the-day
    schedule: '0 19 * * *'
    catch_up: skip
  on-invoice:
    procedure: project/company-acme/procedure/on-invoice
    subscriptions: ['erpnext.invoice.*']
    enabled: false
helpdesk:
  procedure: project/company-acme/procedure/custom-desk
"#
        ),
    )?;
    write(
        root,
        "docs/project/procedure/ask-about-the-day.md",
        &procedure_doc(
            "visibility: local\n",
            "- project/company-acme/policy/evening-rules\n",
        ),
    )?;
    write(
        root,
        "docs/project/policy/evening-rules.md",
        "---\ndescription: Evening rules.\nvisibility: local\n---\n# Evening Rules — Policy\n\n## Rules\n\n## Rationale\n\n## Scope\n\n## Enforcement\n\n## Exceptions\n",
    )?;
    write(
        root,
        "docs/project/procedure/on-invoice.md",
        &procedure_doc("visibility: local\n", ""),
    )?;
    write(
        root,
        "docs/project/procedure/custom-desk.md",
        &procedure_doc(
            "visibility: internal\njail:\n  tools:\n    - docs: get\n",
            "",
        ),
    )?;
    write(
        root,
        "docs/project/procedure/orphan-proc.md",
        &procedure_doc("visibility: local\n", ""),
    )?;
    concept(root, "docs/project/concept/orphan-concept.md", "")?;

    let validation = inspect(root, &home)?;
    assert!(validation.findings.is_empty(), "{:?}", validation.findings);
    let unreferenced: Vec<&Path> = validation
        .notices
        .iter()
        .filter(|n| n.code == NoticeCode::UnreferencedSnippet)
        .map(|n| n.path.as_path())
        .collect();
    assert_eq!(
        unreferenced,
        [
            Path::new("docs/project/concept/orphan-concept.md"),
            Path::new("docs/project/procedure/orphan-proc.md"),
        ]
    );

    // Non-procedure canonical IDs in helpdesk or connector selectors never
    // silence unreferenced notices for ordinary concepts or policies.
    write(
        root,
        "docs/project/policy/orphan-policy.md",
        "---\ndescription: Orphan policy.\nvisibility: local\n---\n# Orphan Policy — Policy\n\n## Rules\n\n## Rationale\n\n## Scope\n\n## Enforcement\n\n## Exceptions\n",
    )?;
    write(
        root,
        "company.yaml",
        &format!(
            r#"schema_version: {COMPANY_SCHEMA_VERSION}
company: acme
procedures:
  ask-about-the-day:
    procedure: project/company-acme/procedure/ask-about-the-day
    schedule: '0 19 * * *'
    catch_up: skip
  on-invoice:
    procedure: project/company-acme/procedure/on-invoice
    subscriptions: ['erpnext.invoice.*']
    enabled: false
connectors:
  public-slack:
    kind: slack
    handle: '@help'
    admit: public_visitors
    app_token: '${{SLACK_APP}}'
    bot_token: '${{SLACK_BOT}}'
    procedure: project/company-acme/policy/orphan-policy
helpdesk:
  procedure: project/company-acme/concept/orphan-concept
"#
        ),
    )?;
    let non_procedure_targets = inspect(root, &home)?;
    assert!(
        non_procedure_targets.findings.is_empty(),
        "{:?}",
        non_procedure_targets.findings
    );
    let non_procedure_unreferenced: Vec<&Path> = non_procedure_targets
        .notices
        .iter()
        .filter(|n| n.code == NoticeCode::UnreferencedSnippet)
        .map(|n| n.path.as_path())
        .collect();
    assert_eq!(
        non_procedure_unreferenced,
        [
            Path::new("docs/project/concept/orphan-concept.md"),
            Path::new("docs/project/policy/orphan-policy.md"),
            Path::new("docs/project/procedure/custom-desk.md"),
            Path::new("docs/project/procedure/orphan-proc.md"),
        ]
    );

    // Reference and visibility checks still apply to excluded company procedures.
    write(
        root,
        "docs/project/procedure/ask-about-the-day.md",
        &procedure_doc(
            "visibility: public\n",
            "- project/company-acme/policy/evening-rules\n- project/company-acme/policy/missing\n",
        ),
    )?;
    let broken = inspect(root, &home)?;
    let codes: Vec<FindingCode> = broken.findings.iter().map(|f| f.code).collect();
    assert!(
        codes.contains(&FindingCode::ReferenceUnresolved),
        "{codes:?}"
    );
    assert!(
        codes.contains(&FindingCode::ReferenceVisibility),
        "{codes:?}"
    );
    Ok(())
}

#[test]
fn shared_domain_procedures_offered_for_company_use_are_excluded_from_unreferenced_notices()
-> Result<(), Box<dyn std::error::Error>> {
    let repo = fsx::temp_dir(&tempfile::Builder::new())?;
    let user_home = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(user_home.path().to_path_buf());
    let root = repo.path();

    write(
        root,
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
        ),
    )?;
    write(root, "docs/project/index.yaml", "listed: []\n")?;
    write(
        root,
        "docs/domain/erpnext/index.yaml",
        "description: ERPNext operations.\nskill: false\n",
    )?;
    // Explicitly offered for company use (each must be excluded from unreferenced notices).
    write(
        root,
        "docs/domain/erpnext/procedure/ask-about-the-day.md",
        &procedure_doc(
            "visibility: local\ndefault_schedule: '0 19 * * *'\ndefault_catch_up: skip\n",
            "",
        ),
    )?;
    write(
        root,
        "docs/domain/erpnext/procedure/on-invoice.md",
        &procedure_doc("default_subscriptions:\n  - erpnext.invoice.*\n", ""),
    )?;
    write(
        root,
        "docs/domain/erpnext/procedure/public-desk.md",
        &procedure_doc("jail:\n  tools:\n    - docs: get\n", ""),
    )?;
    write(
        root,
        "docs/domain/erpnext/procedure/company-listener.md",
        &procedure_doc(
            "subscriptions:\n  - company.member_joined\nsubscription_home: company\n",
            "",
        ),
    )?;
    // Not explicitly offered for company use (must still be reported as unreferenced).
    write(
        root,
        "docs/domain/erpnext/procedure/orphan-domain.md",
        &procedure_doc("", ""),
    )?;
    write(
        root,
        "docs/domain/erpnext/procedure/project-listener.md",
        &procedure_doc(
            "subscriptions:\n  - runner.ci_completed\nsubscription_home: project\n",
            "",
        ),
    )?;
    write(
        root,
        "docs/project/procedure/project-default.md",
        &procedure_doc("default_schedule: '0 9 * * 1'\n", ""),
    )?;

    let validation = inspect(root, &home)?;
    assert!(validation.findings.is_empty(), "{:?}", validation.findings);
    let unreferenced: Vec<&Path> = validation
        .notices
        .iter()
        .filter(|n| n.code == NoticeCode::UnreferencedSnippet)
        .map(|n| n.path.as_path())
        .collect();
    assert_eq!(
        unreferenced,
        [
            Path::new("docs/domain/erpnext/procedure/orphan-domain.md"),
            Path::new("docs/domain/erpnext/procedure/project-listener.md"),
            Path::new("docs/project/procedure/project-default.md"),
        ]
    );

    // Invalid advisory frontmatter still fails validation and does not silence the notice.
    write(
        root,
        "docs/domain/erpnext/procedure/bad-cron.md",
        &procedure_doc("default_schedule: '60 9 * * 1'\n", ""),
    )?;
    let broken = inspect(root, &home)?;
    assert!(
        broken
            .findings
            .iter()
            .any(|f| f.code == FindingCode::DefaultScheduleInvalid),
        "{:?}",
        broken.findings
    );
    assert!(
        broken.notices.iter().any(|n| {
            n.code == NoticeCode::UnreferencedSnippet
                && n.path == Path::new("docs/domain/erpnext/procedure/bad-cron.md")
        }),
        "{:?}",
        broken.notices
    );
    Ok(())
}
