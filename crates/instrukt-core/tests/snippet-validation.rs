//! File-backed validation outcomes independent of CLI rendering.

use std::path::Path;

use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use instrukt_core::docs::{FindingCode, Validation, ValidationRequest, validate};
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
