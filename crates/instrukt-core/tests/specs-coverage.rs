//! File-backed coverage reconciliation and binding discovery.
use std::path::Path;

use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_core::home::Home;
use instrukt_core::ids::{SnippetId, UseCaseId, UseCaseRef};
use instrukt_core::specs::{BindingSet, Counts, Coverage, Debt};
use instrukt_core::{fsx, git};

fn write(root: &Path, relative: &str, text: &str) -> std::io::Result<()> {
    let path = root.join(relative);
    fsx::create_dir_all(path.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
    fsx::write(path, text)
}

const SPEC: &str = "project/demo/spec/feature/things/thing";

fn reference(id: &str) -> Result<UseCaseRef, Box<dyn std::error::Error>> {
    Ok(UseCaseRef {
        spec: SnippetId::parse(SPEC)?,
        use_case: UseCaseId::parse(id)?,
    })
}

fn project(root: &Path, scenarios: &str) -> Result<(), Box<dyn std::error::Error>> {
    git::run(root, ["init"])?;
    write(
        root,
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\n"),
    )?;
    write(
        root,
        "docs/project/spec/feature/things/thing.md",
        &format!("---\ndescription: A thing.\n---\n# Thing — Spec\n\n## Use cases\n\n{scenarios}"),
    )?;
    Ok(())
}

#[test]
fn python_and_rust_bindings_to_the_same_case_count_as_duplicate_debt()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    let home = Home::at_user_home(root.join("home"));
    project(
        root,
        "### UC-TH1: goal\n\n```gherkin\nWhen it runs\nThen it works\n```\n",
    )?;
    write(
        root,
        "tests/test_thing.py",
        &format!(
            "SPEC = \"{SPEC}\"\n@pytest.mark.spec(SPEC, \"UC-TH1\")\ndef test_thing():\n    pass\n"
        ),
    )?;
    write(
        root,
        "src/lib_test.rs",
        &format!("// spec: {SPEC} UC-TH1\n#[test]\nfn realizes() {{}}\n"),
    )?;
    let report = Coverage::measure(root, &home)?;
    let case = reference("UC-TH1")?;
    assert_eq!(
        report.counts(),
        Counts {
            spec_files: 1,
            scenarios: 1,
            bindable: 1,
            anonymous: 0,
            bound: 1,
            unbound: 0,
            multi_bound: 1,
            orphans: 0
        }
    );
    assert_eq!(report.multi_bound(), vec![(&case, 2)]);
    let check = report.check()?;
    assert!(!check.passes());
    let regressions = check.regressions();
    assert_eq!(regressions.len(), 1);
    assert_eq!(regressions[0].debt, Debt::Bindings(case));
    assert_eq!(regressions[0].count, 2);
    assert_eq!(regressions[0].baseline, 1);
    Ok(())
}

#[test]
fn a_detached_citation_to_an_existing_case_is_orphaned() -> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    let home = Home::at_user_home(root.join("home"));
    project(
        root,
        "### UC-TH1: goal\n\n```gherkin\nWhen it runs\nThen it works\n```\n",
    )?;
    write(
        root,
        "tests/thing.rs",
        &format!("// spec: {SPEC} UC-TH1\nstruct NotATest;\n"),
    )?;
    let report = Coverage::measure(root, &home)?;
    assert_eq!(report.unbound(), vec![&reference("UC-TH1")?]);
    assert_eq!(report.orphans().len(), 1);
    let orphan = &report.orphans()[0];
    assert_eq!(orphan.cites.use_case(), Some(&reference("UC-TH1")?));
    assert!(!orphan.is_attached());
    assert_eq!(orphan.test.line, 1);
    assert_eq!(orphan.test.file, Path::new("tests/thing.rs"));
    Ok(())
}

#[cfg(unix)]
#[test]
fn tracked_symlinks_resolving_outside_the_repository_are_not_its_bindings()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path().join("repo");
    fsx::create_dir_all(&root)?;
    git::run(&root, ["init"])?;
    write(
        dir.path(),
        "outside/thing.rs",
        &format!("// spec: {SPEC} UC-TH1\n#[test]\nfn realizes() {{}}\n"),
    )?;
    write(
        &root,
        "tests/inside.rs",
        &format!("// spec: {SPEC} UC-TH2\n#[test]\nfn inside() {{}}\n"),
    )?;
    fsx::symlink(
        dir.path().join("outside/thing.rs"),
        root.join("tests/linked.rs"),
    )?;
    fsx::symlink(dir.path().join("outside"), root.join("tests/linked_dir"))?;
    git::run(&root, ["add", "tests"])?;

    let set = BindingSet::read(&root)?;
    assert_eq!(set.bindings().len(), 1);
    assert_eq!(set.bindings()[0].use_case(), Some(&reference("UC-TH2")?));
    Ok(())
}
