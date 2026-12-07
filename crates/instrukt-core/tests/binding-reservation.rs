//! Reservation ownership across a delivery fold in a real repository.
use std::path::Path;

use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_core::docs::{Corpus, DocsError, fold};
use instrukt_core::home::Home;
use instrukt_core::ids::{SnippetId, TodoSlug, UseCaseId, UseCaseRef};
use instrukt_core::specs::{Answer, RequestedBinding, Reservation};
use instrukt_core::{fsx, git};

const SPEC: &str = "project/demo/spec/feature/things/thing";
const FILE: &str = "docs/project/spec/feature/things/thing.md";
const CASE: &str =
    "### UC-TH1: goal\n\n```gherkin\nGiven a thing\nWhen it is used\nThen it works\n```\n";

fn write(root: &Path, path: &str, body: &str) -> std::io::Result<()> {
    let path = root.join(path);
    fsx::create_dir_all(path.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
    fsx::write(path, body)
}

fn project(spec: &str) -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    git::run(dir.path(), ["init", "-q", "--initial-branch=main"])?;
    write(
        dir.path(),
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\n"),
    )?;
    write(dir.path(), FILE, spec)?;
    Ok(dir)
}

fn spec(reservations: &str, body: &str) -> String {
    format!(
        "---\ndescription: A thing.\n{reservations}---\n\n# Thing — Spec\n\n## Use cases\n\n{body}"
    )
}

#[test]
fn activation_keeps_binding_ownership_until_the_attached_test_delivers()
-> Result<(), Box<dyn std::error::Error>> {
    let owner = TodoSlug::parse("todo-a")?;
    let other = TodoSlug::parse("todo-b")?;
    let pending = format!(
        "<!-- planned-change:{owner} -->\n{CASE}<!-- change:{owner} -->\n{CASE}<!-- /planned-change:{owner} -->\n"
    );
    let dir = project(&spec("", &pending))?;
    let root = dir.path();
    let home = Home::at_user_home(root.join("home"));
    let id = SnippetId::parse(SPEC)?;
    let reference = UseCaseRef {
        spec: id.clone(),
        use_case: UseCaseId::parse("UC-TH1")?,
    };
    let request: RequestedBinding = format!("{SPEC}:UC-TH1").parse()?;
    let claim = || Reservation::check(root, &home, &other, std::slice::from_ref(&request));

    fold(root, &owner)?;
    let activated = Corpus::load(root, &home)?;
    let version = activated
        .snippet(&id)
        .ok_or("missing activated spec")?
        .current();
    assert!(version.pending_blocks().is_empty());
    assert_eq!(
        claim()?,
        Reservation::Checked(vec![(
            reference.clone(),
            Answer::Reserved {
                holder: owner.clone()
            }
        )])
    );

    write(
        root,
        "tests/thing.rs",
        &format!("// spec: {SPEC} UC-TH1\n#[test]\nfn the_thing_works() {{}}\n"),
    )?;
    fold(root, &owner)?;
    assert_eq!(
        claim()?,
        Reservation::Checked(vec![(reference, Answer::Clear)])
    );
    let delivered = Corpus::load(root, &home)?;
    assert_eq!(
        delivered
            .snippet(&id)
            .ok_or("missing delivered spec")?
            .current()
            .body(),
        version.body()
    );
    Ok(())
}

#[test]
fn a_companion_cannot_drop_another_todos_published_binding_reservation()
-> Result<(), Box<dyn std::error::Error>> {
    let parent = spec("binding_reservations: {UC-TH1: todo-a}\n", CASE);
    let dir = project(&parent)?;
    let root = dir.path();
    let companion = "docs/project/spec/feature/things/thing.todo-b.md";
    let next = spec("", CASE);
    write(root, companion, &next)?;
    assert!(matches!(
        fold(root, &TodoSlug::parse("todo-b")?),
        Err(DocsError::FoldRefused { .. })
    ));
    assert_eq!(std::fs::read_to_string(root.join(FILE))?, parent);
    assert_eq!(std::fs::read_to_string(root.join(companion))?, next);
    Ok(())
}
