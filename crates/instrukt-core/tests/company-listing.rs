//! Filesystem-backed `list_companies()` checks through `instrukt_core::config`'s
//! public interface.

use std::path::Path;

use instrukt_core::config::{
    COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, ConfigError, LayerKind, ListedCompany, list_companies,
};
use instrukt_core::fsx;
use instrukt_core::home::{Home, Opening};
use instrukt_core::ids::ProjectSlug;

fn write(path: &Path, text: &str) -> std::io::Result<()> {
    fsx::create_dir_all(path.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
    fsx::write(path, text)
}

fn test_home(dir: &tempfile::TempDir) -> Home {
    Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Quiet)
}

#[test]
fn list_companies_returns_empty_when_companies_dir_is_absent()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = test_home(&dir);
    assert_eq!(list_companies(&home)?, Vec::new());
    Ok(())
}

#[test]
fn list_companies_returns_sorted_valid_companies_and_omits_non_company_folders()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = test_home(&dir);
    let companies = home.companies_dir();
    fsx::create_dir_all(&companies)?;

    // Valid current company (`northwind`) and valid older committed v7 company (`acme`).
    let northwind_dir = companies.join("northwind");
    write(
        &northwind_dir.join(COMPANY_DOCUMENT),
        &format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: northwind\n"),
    )?;

    let acme_dir = companies.join("acme");
    let older_bytes = format!(
        "schema_version: {}\ncompany: acme\n",
        LayerKind::Company.baseline_schema_version()
    );
    let acme_doc = acme_dir.join(COMPANY_DOCUMENT);
    write(&acme_doc, &older_bytes)?;

    // Non-company entries: missing document, misnamed identity, invalid YAML,
    // non-mapping YAML, symlinked company.yaml, non-slug directory, plain file.
    fsx::create_dir_all(companies.join("empty"))?;
    write(
        &companies.join("misnamed").join(COMPANY_DOCUMENT),
        &format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n"),
    )?;
    write(
        &companies.join("broken-yaml").join(COMPANY_DOCUMENT),
        "schema_version: [\n",
    )?;
    write(
        &companies.join("non-mapping").join(COMPANY_DOCUMENT),
        "- not-a-mapping\n",
    )?;

    #[cfg(unix)]
    {
        let linked = companies.join("linked");
        fsx::create_dir_all(&linked)?;
        let target = dir.path().join("outside-company.yaml");
        write(
            &target,
            &format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: linked\n"),
        )?;
        fsx::symlink(&target, linked.join(COMPANY_DOCUMENT))?;
    }

    fsx::create_dir_all(companies.join("Not_A_Slug"))?;
    write(&companies.join("README.txt"), "notes\n")?;

    let listed = list_companies(&home)?;
    assert_eq!(
        listed,
        vec![
            ListedCompany {
                company: ProjectSlug::parse("acme")?,
                home: acme_dir,
            },
            ListedCompany {
                company: ProjectSlug::parse("northwind")?,
                home: northwind_dir,
            },
        ]
    );
    // Converting an older committed company.yaml in memory leaves the file unchanged.
    assert_eq!(std::fs::read_to_string(&acme_doc)?, older_bytes);
    Ok(())
}

#[test]
fn list_companies_propagates_newer_and_unsupported_schema_errors()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = test_home(&dir);
    write(
        &home.companies_dir().join("future").join(COMPANY_DOCUMENT),
        &format!(
            "schema_version: {}\ncompany: future\n",
            COMPANY_SCHEMA_VERSION + 1
        ),
    )?;
    assert!(matches!(
        list_companies(&home),
        Err(ConfigError::NewerSchema { found, current, .. })
            if found == COMPANY_SCHEMA_VERSION + 1 && current == COMPANY_SCHEMA_VERSION
    ));

    let legacy_dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let legacy_home = test_home(&legacy_dir);
    let baseline = LayerKind::Company.baseline_schema_version();
    write(
        &legacy_home
            .companies_dir()
            .join("legacy")
            .join(COMPANY_DOCUMENT),
        &format!("schema_version: {}\ncompany: legacy\n", baseline - 1),
    )?;
    assert!(matches!(
        list_companies(&legacy_home),
        Err(ConfigError::UnsupportedSchema { found, baseline: b, .. })
            if found == baseline - 1 && b == baseline
    ));
    Ok(())
}
