//! Where a company home keeps its settings: `company.yaml`, beside the
//! project layer its repository commits
//! (`project/instrukt/spec/feature/configuration/company-homes`, The home).

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_yaml_ng::{Mapping, Value};

use super::_error::{ConfigError, Finding, FindingKind};
use super::_layer::{
    InitOutcome, Layer, MigrationOutcome, WRITE_LOCK_TIMEOUT, elapsed_ms, lock_path, migrate, write,
};
use super::_schema::COMPANY_SCHEMA_VERSION;
use crate::fsx::{LockGuard, atomic_write};
use crate::home::Home;
use crate::ids::ProjectSlug;

/// The file name of a company home's settings document.
pub const COMPANY_DOCUMENT: &str = "company.yaml";

/// What a company home keeps on the computer and its repository ignores:
/// the secrets file, the other checkouts and instrukt's local state, as the
/// home's `.gitignore` lines
/// (`project/instrukt/spec/feature/configuration/company-homes`).
pub(crate) const COMPANY_IGNORED: [&str; 3] = ["/secrets.env", "/projects/", "/.instrukt/"];

/// The settings document of company `name`'s home, `company.yaml`, or
/// `None` when the home holds none. A link there is refused.
#[cfg(test)]
pub(crate) fn resolve(home: &Home, name: &ProjectSlug) -> Result<Option<PathBuf>, ConfigError> {
    resolve_in(&home.company_dir(name))
}

/// The settings document `company.yaml` in `dir`, or `None` when absent.
/// A symbolic link there is refused.
pub(crate) fn resolve_in(dir: &Path) -> Result<Option<PathBuf>, ConfigError> {
    let company = dir.join(COMPANY_DOCUMENT);
    Ok(present(&company)?.then_some(company))
}

fn present(path: &Path) -> Result<bool, ConfigError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(ConfigError::LinkedCompanyDocument {
            path: path.to_path_buf(),
        }),
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(ConfigError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Writes the settings document of company `name` into `dir`: its ignore
/// lines first, then `company.yaml` holding the current schema version and
/// the name, when `dir` holds none. Returns whether it wrote one. The
/// caller holds whatever lock serializes writers of `dir`.
pub fn write_company_settings(dir: &Path, name: &ProjectSlug) -> Result<bool, ConfigError> {
    ignore_local_material(dir)?;
    let path = dir.join(COMPANY_DOCUMENT);
    if present(&path)? {
        return Ok(false);
    }
    let mut document = Mapping::new();
    document.insert(
        Value::String("schema_version".to_owned()),
        Value::Number(COMPANY_SCHEMA_VERSION.into()),
    );
    document.insert(
        Value::String("company".to_owned()),
        Value::String(name.to_string()),
    );
    write(&path, &[], &Value::Mapping(document))?;
    Ok(true)
}

/// Appends each line of [`COMPANY_IGNORED`] the `.gitignore` of the company
/// home at `dir` lacks, keeping every other line as it is. A `.gitignore`
/// that is a symbolic link is refused before anything is read or written:
/// the file may come from a cloned repository, and nothing outside the home
/// is read through it.
pub(crate) fn ignore_local_material(dir: &Path) -> Result<(), ConfigError> {
    let path = dir.join(".gitignore");
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(ConfigError::LinkedIgnoreFile { path });
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(ConfigError::Read { path, source }),
    }
    let current = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(source) => return Err(ConfigError::Read { path, source }),
    };
    let present: std::collections::BTreeSet<&str> = current.lines().map(str::trim).collect();
    let missing: Vec<&str> = COMPANY_IGNORED
        .into_iter()
        .filter(|line| !present.contains(line))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let mut text = current.clone();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for line in missing {
        text.push_str(line);
        text.push('\n');
    }
    atomic_write(&path, text.as_bytes())?;
    Ok(())
}

/// [`init`](super::_layer::init) of the company home `name`, its folder
/// `dir` made: an existing document is migrated, an absent one written as
/// `company.yaml`.
pub(super) fn init_company(
    home: &Home,
    layer: &Layer,
    name: &ProjectSlug,
    dir: &Path,
    started: Instant,
) -> Result<InitOutcome, ConfigError> {
    if resolve_in(dir)?.is_some() {
        return match migrate(home, layer)? {
            MigrationOutcome::Migrated { from } => Ok(InitOutcome::Migrated { from }),
            MigrationOutcome::AlreadyCurrent | MigrationOutcome::Absent => {
                Ok(InitOutcome::AlreadyCurrent)
            }
        };
    }
    let path = layer.path(home);
    let _lock = LockGuard::acquire(&lock_path(home, &path), WRITE_LOCK_TIMEOUT)?;
    if !write_company_settings(dir, name)? {
        return Ok(InitOutcome::AlreadyCurrent);
    }
    tracing::debug!(
        event = "config_initialized",
        path = %path.display(),
        schema_version = layer.kind().current_schema_version(),
        duration_ms = elapsed_ms(started),
    );
    Ok(InitOutcome::Created)
}

/// What the company home `name` (or its linked worktree `dir`) keeps on
/// the computer that its repository tracks or does not ignore, and whether
/// `company.yaml` is untracked or ignored, each a finding naming the path
/// (`project/instrukt/spec/feature/configuration/company-homes`, "What
/// stays out of the repository"). Nothing outside a git working tree.
pub(super) fn local_material_in(
    name: &crate::ids::ProjectSlug,
    dir: &Path,
) -> Result<Vec<Finding>, ConfigError> {
    if crate::git::worktree_root(dir)?.is_none() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for line in COMPANY_IGNORED {
        let relative = line.trim_matches('/');
        let path = dir.join(relative);
        let tracked = !crate::git::run(dir, ["ls-files", "--", relative])?
            .trim()
            .is_empty();
        let message = if tracked {
            "the home's repository tracks it; it stays on this computer, so untrack it with `git rm -r --cached` and commit".to_owned()
        } else if path.exists() && !crate::git::succeeds(dir, ["check-ignore", "-q", relative])? {
            format!(
                "the home's repository does not ignore it; `instrukt config init --company {name}` adds its ignore line"
            )
        } else {
            continue;
        };
        found.push(Finding {
            document: path,
            key: "repository".into(),
            kind: FindingKind::LeavesTheComputer,
            message,
            door: super::_error::FindingDoor::ConfigValidate,
        });
    }
    let tracked = !crate::git::run(dir, ["ls-files", "--", COMPANY_DOCUMENT])?
        .trim()
        .is_empty();
    let ignored =
        crate::git::succeeds(dir, ["check-ignore", "-q", "--no-index", COMPANY_DOCUMENT])?;
    if !tracked || ignored {
        let message = match (tracked, ignored) {
            (false, true) => "the home's repository ignores and does not track it; remove `/company.yaml` from `.gitignore`, stage `company.yaml`, and commit".to_owned(),
            (false, false) => "the home's repository does not track it; stage `company.yaml` and commit".to_owned(),
            (true, true) => "the home's repository ignores it in `.gitignore`; remove `/company.yaml` from `.gitignore` and commit".to_owned(),
            (true, false) => unreachable!(),
        };
        found.push(Finding {
            document: dir.join(COMPANY_DOCUMENT),
            key: "repository".into(),
            kind: FindingKind::CompanyDocumentNotTracked,
            message,
            door: super::_error::FindingDoor::ConfigValidate,
        });
    }
    Ok(found)
}

#[cfg(test)]
pub(super) fn local_material(
    home: &Home,
    name: &crate::ids::ProjectSlug,
) -> Result<Vec<Finding>, ConfigError> {
    local_material_in(name, &home.company_dir(name))
}

#[cfg(test)]
mod tests {
    use super::super::_layer::CONFIG_FILE_NAME;
    use super::{
        COMPANY_DOCUMENT, ConfigError, Home, PathBuf, ProjectSlug, lock_path, resolve,
        write_company_settings,
    };

    fn acme() -> ProjectSlug {
        ProjectSlug::parse("acme").unwrap()
    }

    fn home_with(files: &[(&str, &str)]) -> (tempfile::TempDir, Home, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(root.path().to_path_buf());
        let dir = home.company_dir(&acme());
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        (root, home, dir)
    }

    const COMPANY_YAML: &str = "company: acme\n";
    fn project_layer() -> String {
        format!(
            "schema_version: {}\nproject: company-acme\ncompany_repository: true\n",
            crate::config::PROJECT_SCHEMA_VERSION
        )
    }

    #[test]
    fn company_yaml_beside_a_project_layer_is_present() {
        let (_root, home, dir) = home_with(&[
            (COMPANY_DOCUMENT, COMPANY_YAML),
            (CONFIG_FILE_NAME, &project_layer()),
        ]);
        assert_eq!(
            resolve(&home, &acme()).unwrap(),
            Some(dir.join(COMPANY_DOCUMENT))
        );
    }

    #[test]
    fn a_generated_home_without_company_yaml_holds_no_company_document() {
        let (_root, home, _dir) = home_with(&[(CONFIG_FILE_NAME, &project_layer())]);
        assert_eq!(resolve(&home, &acme()).unwrap(), None);
    }

    #[test]
    fn the_company_document_and_the_project_layer_beside_it_never_share_a_lock() {
        let (_root, home, dir) = home_with(&[]);
        assert_ne!(
            lock_path(&home, &dir.join(COMPANY_DOCUMENT)),
            lock_path(&home, &dir.join(CONFIG_FILE_NAME))
        );
    }

    #[test]
    fn an_ignore_file_that_is_a_link_is_refused_and_nothing_is_read_through_it() {
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secrets.env");
        let secret_bytes = "GITHUB_TOKEN=machine-secret-4f1e\n";
        std::fs::write(&secret, secret_bytes).unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&secret, dir.path().join(".gitignore")).unwrap();
        let error = write_company_settings(dir.path(), &acme()).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::LinkedIgnoreFile { ref path } if path == &dir.path().join(".gitignore")
        ));
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), secret_bytes);
        assert!(
            std::fs::symlink_metadata(dir.path().join(".gitignore"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        // Nothing was written into the tree: it holds the link alone.
        let held: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(held, [std::ffi::OsString::from(".gitignore")]);
    }

    #[test]
    fn writing_settings_never_replaces_a_document_the_home_holds() {
        let dir = tempfile::tempdir().unwrap();
        let held = "company: acme\nmine: 1\n";
        std::fs::write(dir.path().join(COMPANY_DOCUMENT), held).unwrap();
        assert!(!write_company_settings(dir.path(), &acme()).unwrap());
        assert_eq!(
            std::fs::read_to_string(dir.path().join(COMPANY_DOCUMENT)).unwrap(),
            held
        );
    }

    #[test]
    fn a_symlinked_company_yaml_is_refused() {
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("outside.yaml");
        std::fs::write(&target, COMPANY_YAML).unwrap();

        // Symlinked company.yaml is refused.
        let (_root, home, dir) = home_with(&[]);
        std::os::unix::fs::symlink(&target, dir.join(COMPANY_DOCUMENT)).unwrap();
        assert!(matches!(
            resolve(&home, &acme()),
            Err(ConfigError::LinkedCompanyDocument { .. })
        ));
    }

    #[test]
    fn local_material_flags_untracked_or_ignored_company_yaml_and_tracked_secrets() {
        let (_root, home, dir) = home_with(&[]);
        crate::git::run(&dir, ["init", "-q"]).unwrap();
        crate::git::run(&dir, ["config", "user.email", "test@example.com"]).unwrap();
        crate::git::run(&dir, ["config", "user.name", "Test"]).unwrap();
        write_company_settings(&dir, &acme()).unwrap();

        // Untracked company.yaml is a finding.
        let findings = super::local_material(&home, &acme()).unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].kind,
            super::FindingKind::CompanyDocumentNotTracked
        );

        // Tracking company.yaml clears the finding.
        crate::git::run(&dir, ["add", ".gitignore", COMPANY_DOCUMENT]).unwrap();
        crate::git::run(&dir, ["commit", "-q", "-m", "initial"]).unwrap();
        assert!(super::local_material(&home, &acme()).unwrap().is_empty());

        // Adding /company.yaml back to .gitignore while tracked still reports it (--no-index).
        let mut ignore = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
        ignore.push_str("/company.yaml\n");
        std::fs::write(dir.join(".gitignore"), ignore).unwrap();
        let findings = super::local_material(&home, &acme()).unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].kind,
            super::FindingKind::CompanyDocumentNotTracked
        );
    }
}
