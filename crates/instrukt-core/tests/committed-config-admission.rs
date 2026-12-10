//! Integration tests for committed default-branch config admission and
//! linked company worktree layer resolution.

use std::path::Path;

use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, CONFIG_FILE_NAME, ConfigError, Env,
    FindingKind, Layer, PROJECT_SCHEMA_VERSION, committed_root_document,
};
use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::home::{Home, Opening};
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::publication::PublishedRecord;

fn commit_files(
    dir: &Path,
    files: &[(&str, &str)],
    message: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    if !dir.join(".git").exists() {
        git::run(dir, ["init", "--quiet", "--initial-branch=main"])?;
        git::run(dir, ["config", "user.email", "test@example.com"])?;
        git::run(dir, ["config", "user.name", "Test"])?;
    }
    for (name, content) in files {
        fsx::write(dir.join(name), content)?;
        git::run(dir, ["add", *name])?;
    }
    git::run(dir, ["commit", "--quiet", "-m", message])?;
    Ok(())
}

#[test]
fn admitted_load_ignores_dirty_working_tree_configs_and_refuses_committed_symlinks()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let dir = tmp.path();
    let home = Home::at_user_home(dir.join("home")).opened(Opening::Diagnostic);
    fsx::create_dir_all(home.publication_state_dir())?;

    // 1. Published project with valid committed `instrukt.yaml` on `main`,
    //    plus dirty/broken uncommitted edit on disk.
    let project_checkout = dir.join("proj");
    fsx::create_dir_all(&project_checkout)?;
    commit_files(
        &project_checkout,
        &[(
            CONFIG_FILE_NAME,
            &format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: proj\nboard: acme/1\nmodules: {{todos: false}}\n",
            ),
        )],
        "init proj",
    )?;
    let head = git::run(&project_checkout, ["rev-parse", "HEAD"])?;
    let record = PublishedRecord {
        project: ProjectSlug::parse("proj")?,
        checkout: project_checkout.clone(),
        commit: CommitSha::parse(head.trim())?,
        remote: None,
    };
    fsx::write(
        home.publication_state_dir().join("proj.yaml"),
        serde_yaml_ng::to_string(&record)?,
    )?;

    // Dirty broken edit on disk in project checkout must be ignored.
    fsx::write(
        project_checkout.join(CONFIG_FILE_NAME),
        "schema_version: [\n",
    )?;

    // 2. Company home with valid committed `company.yaml` and `instrukt.yaml`,
    //    plus dirty/broken uncommitted edits to both on disk.
    let acme = ProjectSlug::parse("acme")?;
    let company_dir = home.company_dir(&acme);
    fsx::create_dir_all(&company_dir)?;
    commit_files(
        &company_dir,
        &[
            (
                COMPANY_DOCUMENT,
                &format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n"),
            ),
            (
                CONFIG_FILE_NAME,
                &format!(
                    "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n",
                ),
            ),
        ],
        "init company",
    )?;
    fsx::write(company_dir.join(COMPANY_DOCUMENT), "schema_version: [\n")?;
    fsx::write(company_dir.join(CONFIG_FILE_NAME), "schema_version: [\n")?;

    let candidate = Admitted::load(&home)?;
    assert!(candidate.complete, "{:?}", candidate.findings);
    let proj = candidate
        .generation
        .projects()
        .iter()
        .find(|p| p.slug.as_str() == "proj")
        .ok_or("expected admitted project `proj`")?;
    assert_eq!(
        proj.config.get(Some("board"), &Env::default())?,
        serde_yaml_ng::Value::String("acme/1".into())
    );
    let comp = candidate
        .generation
        .company(&acme)
        .ok_or("expected admitted company `acme`")?;
    assert_eq!(
        comp.home_config
            .get(Some("company_name"), &Env::default())?,
        serde_yaml_ng::Value::String("Acme".into())
    );

    // 3. Committed change on `main` is admitted on next load.
    commit_files(
        &project_checkout,
        &[(
            CONFIG_FILE_NAME,
            &format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: proj\nboard: acme/2\nmodules: {{todos: false}}\n",
            ),
        )],
        "update board",
    )?;
    let updated = Admitted::load(&home)?;
    assert!(updated.complete, "{:?}", updated.findings);
    let updated_proj = updated
        .generation
        .projects()
        .iter()
        .find(|p| p.slug.as_str() == "proj")
        .ok_or("expected updated project `proj`")?;
    assert_eq!(
        updated_proj.config.get(Some("board"), &Env::default())?,
        serde_yaml_ng::Value::String("acme/2".into())
    );

    // 4. Committed symlinked `instrukt.yaml` and `company.yaml` are refused fail-closed.
    #[cfg(unix)]
    {
        let target = dir.join("outside.yaml");
        fsx::write(
            &target,
            format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: proj\n"),
        )?;
        let proj_yaml = project_checkout.join(CONFIG_FILE_NAME);
        let _ = fsx::remove_file(&proj_yaml);
        fsx::symlink(&target, &proj_yaml)?;
        git::run(&project_checkout, ["add", CONFIG_FILE_NAME])?;
        git::run(&project_checkout, ["commit", "--quiet", "-m", "symlink"])?;

        let comp_yaml = company_dir.join(COMPANY_DOCUMENT);
        let _ = fsx::remove_file(&comp_yaml);
        fsx::symlink(&target, &comp_yaml)?;
        git::run(&company_dir, ["add", COMPANY_DOCUMENT])?;
        git::run(&company_dir, ["commit", "--quiet", "-m", "symlink"])?;

        assert!(matches!(
            committed_root_document(&project_checkout, CONFIG_FILE_NAME),
            Err(ConfigError::LinkedDocument { ref path }) if path == &proj_yaml
        ));
        assert!(matches!(
            committed_root_document(&company_dir, COMPANY_DOCUMENT),
            Err(ConfigError::LinkedCompanyDocument { ref path }) if path == &comp_yaml
        ));

        let refused = Admitted::load(&home)?;
        assert!(!refused.complete);
        assert!(
            refused.findings.iter().any(|f| {
                f.document == proj_yaml && f.key.is_empty() && f.kind == FindingKind::InvalidValue
            }),
            "expected project symlink refusal finding, got: {:?}",
            refused.findings
        );
        assert!(
            refused.findings.iter().any(|f| {
                f.document == comp_yaml && f.key.is_empty() && f.kind == FindingKind::InvalidValue
            }),
            "expected company symlink refusal finding, got: {:?}",
            refused.findings
        );
    }

    Ok(())
}

#[test]
fn committed_root_document_returns_none_when_absent_and_company_at_resolves_linked_worktree()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().join("home"));
    let company = ProjectSlug::parse("acme")?;
    let company_home = home.company_dir(&company);
    fsx::create_dir_all(&company_home)?;
    commit_files(&company_home, &[("README.md", "acme\n")], "initial")?;

    // Absent on committed `main` returns Ok(None), even if uncommitted file sits on disk.
    fsx::write(
        company_home.join(COMPANY_DOCUMENT),
        format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n"),
    )?;
    assert_eq!(
        committed_root_document(&company_home, COMPANY_DOCUMENT)?,
        None
    );

    let worktree = dir.path().join("acme-wt");
    git::run(
        &company_home,
        [
            "worktree",
            "add",
            "--quiet",
            "-b",
            "feat/edit",
            worktree.to_string_lossy().as_ref(),
        ],
    )?;
    let nested = worktree.join("docs");
    fsx::create_dir_all(&nested)?;
    let canonical_wt = worktree.canonicalize()?;

    // Inside linked worktree (root or subdir) resolves to `<worktree>/company.yaml`.
    let from_wt = Layer::company_at(&home, &company, &nested)?;
    assert_eq!(
        from_wt,
        Layer::Company {
            name: company.clone(),
            checkout: Some(canonical_wt.clone()),
        }
    );
    assert_eq!(from_wt.path(&home), canonical_wt.join(COMPANY_DOCUMENT));

    // Primary home checkout and unrelated directories resolve to `~/.instrukt/companies/<name>/company.yaml`.
    let from_primary = Layer::company_at(&home, &company, &company_home)?;
    assert_eq!(from_primary, Layer::company(company.clone()));
    assert_eq!(
        from_primary.path(&home),
        company_home.join(COMPANY_DOCUMENT)
    );

    let unrelated = dir.path().join("other");
    fsx::create_dir_all(&unrelated)?;
    let from_other = Layer::company_at(&home, &company, &unrelated)?;
    assert_eq!(from_other, Layer::company(company));

    Ok(())
}
