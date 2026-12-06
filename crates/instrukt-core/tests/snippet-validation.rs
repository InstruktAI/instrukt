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
