//! Integration tests for committed default-branch config admission and
//! linked company worktree layer resolution.

mod common;

use std::path::Path;

use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, CONFIG_FILE_NAME, ConfigError,
    EmailAdmission, Env, FindingKind, Layer, PROJECT_SCHEMA_VERSION, SecretSource,
    committed_root_document, committed_tree_blob, set_secret_in,
};
use instrukt_core::fsx;
use instrukt_core::home::{Home, Opening};
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::publication::PublishedRecord;

fn commit_files(
    dir: &Path,
    files: &[(&str, &str)],
    message: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    if !dir.join(".git").exists() {
        common::git(dir, ["init", "--quiet", "--initial-branch=main"])?;
    }
    for (name, content) in files {
        fsx::write(dir.join(name), content)?;
        common::git(dir, ["add", *name])?;
    }
    common::git(dir, ["commit", "--quiet", "-m", message])?;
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
    let head = common::git(&project_checkout, ["rev-parse", "HEAD"])?;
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
        common::git(&project_checkout, ["add", CONFIG_FILE_NAME])?;
        common::git(&project_checkout, ["commit", "--quiet", "-m", "symlink"])?;

        let comp_yaml = company_dir.join(COMPANY_DOCUMENT);
        let _ = fsx::remove_file(&comp_yaml);
        fsx::symlink(&target, &comp_yaml)?;
        common::git(&company_dir, ["add", COMPANY_DOCUMENT])?;
        common::git(&company_dir, ["commit", "--quiet", "-m", "symlink"])?;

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
    common::git(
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

#[test]
fn committed_tree_blob_rejects_symlink_ancestors_and_email_secret_rotation_leaves_connector_secrets_untouched()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().join("home")).opened(Opening::Diagnostic);
    let acme = ProjectSlug::parse("acme")?;
    let company_home = home.company_dir(&acme);
    fsx::create_dir_all(&company_home)?;

    commit_files(
        &company_home,
        &[
            (
                COMPANY_DOCUMENT,
                &format!(
                    "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nemail:\n  host: smtp-relay.brevo.com\n  port: 587\n  username: acme@smtp.example\n  password: '${{BREVO_SMTP_KEY}}'\n  from: 'acme@instrukt.ai'\n"
                ),
            ),
            (
                CONFIG_FILE_NAME,
                &format!(
                    "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n"
                ),
            ),
        ],
        "init acme",
    )?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme.clone()),
        "BREVO_SMTP_KEY",
        "key-v1",
    )?;

    let gen1 = Admitted::load(&home)?;
    assert!(gen1.complete, "{:?}", gen1.findings);
    let comp1 = gen1.generation.company(&acme).ok_or("missing acme")?;
    assert_eq!(
        comp1.secrets.resolve("${BREVO_SMTP_KEY}"),
        None,
        "SMTP password must NOT populate AdmittedCompany.secrets (connector identity map)"
    );
    let head = comp1
        .committed_head
        .as_deref()
        .ok_or("expected pinned committed_head")?;
    assert_eq!(
        committed_tree_blob(&company_home, head, "email-templates/verification.yaml")?,
        None
    );

    // Rotating the SMTP key updates `email` while keeping `secrets` untouched.
    set_secret_in(
        &home,
        &SecretSource::Company(acme.clone()),
        "BREVO_SMTP_KEY",
        "key-v2",
    )?;
    let gen2 = Admitted::load(&home)?;
    let comp2 = gen2.generation.company(&acme).ok_or("missing acme")?;
    assert_eq!(comp1.secrets, comp2.secrets);
    match &comp2.email {
        EmailAdmission::Admitted(cfg) => assert_eq!(cfg.password.expose(), "key-v2"),
        other => return Err(format!("expected admitted email, got {other:?}").into()),
    }

    // A symlinked ancestor directory (`email-templates -> outside`) must fail closed
    // even when querying a missing descendant beneath it.
    #[cfg(unix)]
    {
        let outside = dir.path().join("outside-templates");
        fsx::create_dir_all(&outside)?;
        fsx::symlink(&outside, company_home.join("email-templates"))?;
        common::git(&company_home, ["add", "email-templates"])?;
        common::git(&company_home, ["commit", "--quiet", "-m", "symlink dir"])?;
        let sym_head = common::git(&company_home, ["rev-parse", "HEAD"])?;
        let err = committed_tree_blob(
            &company_home,
            sym_head.trim(),
            "email-templates/verification.yaml",
        )
        .expect_err("symlink ancestor must fail closed rather than look absent");
        assert!(
            err.to_string().contains("symbolic link"),
            "unexpected error: {err}"
        );
    }

    Ok(())
}

#[test]
fn a_file_is_read_once_per_commit_id_and_again_for_a_name_that_moves()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let repo = tmp.path().join("repo");
    fsx::create_dir_all(&repo)?;
    let read = |commit: &str, path: &str| committed_tree_blob(&repo, commit, path);

    commit_files(&repo, &[("a.yaml", "first")], "first")?;
    let first = common::git(&repo, ["rev-parse", "HEAD"])?;
    assert_eq!(read(&first, "a.yaml")?, Some(b"first".to_vec()));
    assert_eq!(read(&first, "b.yaml")?, None);
    assert_eq!(read("HEAD", "a.yaml")?, Some(b"first".to_vec()));
    assert_eq!(read("HEAD", "b.yaml")?, None);

    // The name follows the new commit; each id keeps what it holds.
    commit_files(
        &repo,
        &[("a.yaml", "second"), ("b.yaml", "added")],
        "second",
    )?;
    let second = common::git(&repo, ["rev-parse", "HEAD"])?;
    assert_eq!(read("HEAD", "a.yaml")?, Some(b"second".to_vec()));
    assert_eq!(read("HEAD", "b.yaml")?, Some(b"added".to_vec()));
    assert_eq!(read(&second, "a.yaml")?, Some(b"second".to_vec()));
    assert_eq!(read(&second, "b.yaml")?, Some(b"added".to_vec()));
    assert_eq!(read(&first, "b.yaml")?, None);

    // Another repository is asked itself, and its failure is not kept.
    let other = tmp.path().join("other");
    fsx::create_dir_all(&other)?;
    commit_files(&other, &[("a.yaml", "elsewhere")], "elsewhere")?;
    assert!(committed_tree_blob(&other, &first, "a.yaml").is_err());
    let from = repo.to_string_lossy();
    common::git(&other, ["fetch", "--quiet", from.as_ref(), "main"])?;
    assert_eq!(
        committed_tree_blob(&other, &first, "a.yaml")?,
        Some(b"first".to_vec())
    );

    // With the objects gone git can answer nothing; what was read by id
    // still holds, and a name is asked again and refused.
    fsx::remove_dir_all(repo.join(".git").join("objects"))?;
    assert_eq!(read(&first, "a.yaml")?, Some(b"first".to_vec()));
    assert_eq!(read(&second, "b.yaml")?, Some(b"added".to_vec()));
    assert!(read("HEAD", "a.yaml").is_err());
    Ok(())
}

#[test]
fn a_replacement_ref_does_not_change_what_a_commit_id_holds()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let repo = tmp.path().join("repo");
    fsx::create_dir_all(&repo)?;
    commit_files(&repo, &[("a.yaml", "first")], "first")?;
    let first = common::git(&repo, ["rev-parse", "HEAD"])?;
    commit_files(&repo, &[("a.yaml", "second")], "second")?;
    let second = common::git(&repo, ["rev-parse", "HEAD"])?;
    common::git(&repo, ["replace", &first, &second])?;
    assert_eq!(
        committed_tree_blob(&repo, &first, "a.yaml")?,
        Some(b"first".to_vec())
    );
    Ok(())
}

#[test]
fn a_company_home_is_admitted_from_the_one_commit_its_branch_has_now()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(tmp.path().join("home")).opened(Opening::Diagnostic);
    let acme = ProjectSlug::parse("acme")?;
    let dir = home.company_dir(&acme);
    fsx::create_dir_all(&dir)?;
    let company = format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n");
    let project = |name: &str| {
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\ncompany_name: {name}\nmodules: {{todos: false}}\n",
        )
    };
    let admitted = || -> Result<_, Box<dyn std::error::Error>> {
        let candidate = Admitted::load(&home)?;
        let company = candidate.generation.company(&acme).ok_or("not admitted")?;
        Ok((
            company.committed_head.clone(),
            company
                .home_config
                .get(Some("company_name"), &Env::default())
                .ok(),
        ))
    };

    // Only the project document changes between the two admissions.
    for name in ["Acme", "Acme Works"] {
        commit_files(
            &dir,
            &[
                (COMPANY_DOCUMENT, &company),
                (CONFIG_FILE_NAME, &project(name)),
            ],
            name,
        )?;
        let head = common::git(&dir, ["rev-parse", "HEAD"])?;
        assert_eq!(
            admitted()?,
            (Some(head), Some(serde_yaml_ng::Value::String(name.into())))
        );
    }
    Ok(())
}
