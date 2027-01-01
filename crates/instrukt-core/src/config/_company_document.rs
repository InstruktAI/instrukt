//! Where a company home keeps its settings: `company.yaml`, beside the
//! project layer its repository commits
//! (`project/instrukt/spec/feature/configuration/company-homes`, The home).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_yaml_ng::{Mapping, Value};

use super::_error::{ConfigError, Finding, FindingKind};
use super::_layer::{
    InitOutcome, Layer, MigrationOutcome, WRITE_LOCK_TIMEOUT, elapsed_ms, lock_path, migrate, write,
};
use super::_schema::{COMPANY_SCHEMA_VERSION, LayerKind};
use crate::fsx::{LockGuard, atomic_write};
use crate::home::Home;
use crate::ids::{ProjectSlug, SnippetId};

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

/// Canonical procedure snippet IDs selected by a company repository's
/// `company.yaml` (`procedures.<key>.procedure`, `connectors.<name>.procedure`
/// on `admit: public_visitors`, `helpdesk.procedure`, and
/// `email_responders.<key>.procedure` / `reviewer_procedure`).
///
/// Refuses a symlinked `company.yaml` fail-closed. Absent, unparseable,
/// unsupported-schema, or company-mismatched documents return an empty set so
/// documentation validation leaves `company.yaml` schema findings to
/// `instrukt config validate --company <name>`.
pub(crate) fn company_referenced_procedures(
    repo_root: &Path,
    expected_company: &ProjectSlug,
) -> Result<BTreeSet<SnippetId>, ConfigError> {
    let Some(path) = resolve_in(repo_root)? else {
        return Ok(BTreeSet::new());
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(source) => return Err(ConfigError::Read { path, source }),
    };
    let Ok(raw) = serde_yaml_ng::from_slice::<Value>(&bytes) else {
        return Ok(BTreeSet::new());
    };
    let Value::Mapping(_) = raw else {
        return Ok(BTreeSet::new());
    };
    let current = LayerKind::Company.current_schema_version();
    let baseline = LayerKind::Company.baseline_schema_version();
    let value = match raw.get("schema_version").and_then(Value::as_u64) {
        Some(v) if v == current => raw,
        Some(v) if (baseline..current).contains(&v) => {
            super::_migrate::upcycle(raw, LayerKind::Company, None)
        }
        _ => return Ok(BTreeSet::new()),
    };
    let Some(declared_company) = value
        .get("company")
        .and_then(Value::as_str)
        .and_then(|s| ProjectSlug::parse(s).ok())
    else {
        return Ok(BTreeSet::new());
    };
    if &declared_company != expected_company {
        return Ok(BTreeSet::new());
    }

    let mut referenced = BTreeSet::new();
    if let Some(procedures) = value.get("procedures").and_then(Value::as_mapping) {
        for (key, entry) in procedures {
            let mut single = Mapping::new();
            single.insert(key.clone(), entry.clone());
            let single_val = Value::Mapping(single);
            let mut findings = Vec::new();
            super::_company::check_procedures(&single_val, "procedures", &mut findings);
            let mut wrapper = Mapping::new();
            wrapper.insert(Value::String("procedures".to_owned()), single_val);
            super::_company::check_procedures_reach(
                expected_company,
                &Value::Mapping(wrapper),
                &mut findings,
            );
            if findings.is_empty()
                && let Some(raw_id) = entry.get("procedure").and_then(Value::as_str)
                && let Some(id) = in_company_procedure_reach(raw_id, expected_company)
            {
                referenced.insert(id);
            }
        }
    }
    if let Some(connectors) = value.get("connectors").and_then(Value::as_mapping) {
        for entry in connectors.values() {
            if entry.get("admit").and_then(Value::as_str) == Some("public_visitors")
                && let Some(raw_id) = entry.get("procedure").and_then(Value::as_str)
                && let Some(id) = in_company_procedure_reach(raw_id, expected_company)
            {
                referenced.insert(id);
            }
        }
    }
    if let Some(helpdesk) = value.get("helpdesk").and_then(Value::as_mapping)
        && let Some(raw_id) = helpdesk.get("procedure").and_then(Value::as_str)
        && let Some(id) = in_company_procedure_reach(raw_id, expected_company)
    {
        referenced.insert(id);
    }
    if let Some(responders) = value.get("email_responders").and_then(Value::as_mapping) {
        for entry in responders.values() {
            let Some(fields) = entry.as_mapping() else {
                continue;
            };
            for field in ["procedure", "reviewer_procedure"] {
                if let Some(raw_id) = fields.get(field).and_then(Value::as_str)
                    && let Some(id) = in_company_procedure_reach(raw_id, expected_company)
                {
                    referenced.insert(id);
                }
            }
        }
    }
    Ok(referenced)
}

fn in_company_procedure_reach(raw: &str, company: &ProjectSlug) -> Option<SnippetId> {
    let id = SnippetId::parse(raw).ok()?;
    if id.taxonomy() != Some("procedure") {
        return None;
    }
    if id.domain().as_ref().map(|d| d.as_str()) == Some("system") {
        return None;
    }
    if let Some(slug) = id.project_slug()
        && super::_identity::company_key_from_repository(&slug).as_ref() != Some(company)
    {
        return None;
    }
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::super::_layer::CONFIG_FILE_NAME;
    use super::{
        BTreeSet, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, ConfigError, Home, LayerKind, PathBuf,
        ProjectSlug, SnippetId, company_referenced_procedures, lock_path, resolve,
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
        crate::git::run_test_isolated(&dir, ["init", "-q"]).unwrap();
        write_company_settings(&dir, &acme()).unwrap();

        // Untracked company.yaml is a finding.
        let findings = super::local_material(&home, &acme()).unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].kind,
            super::FindingKind::CompanyDocumentNotTracked
        );

        // Tracking company.yaml clears the finding.
        crate::git::run_test_isolated(&dir, ["add", ".gitignore", COMPANY_DOCUMENT]).unwrap();
        crate::git::run_test_isolated(&dir, ["commit", "-q", "-m", "initial"]).unwrap();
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

    #[test]
    fn company_referenced_procedures_extracts_valid_selectors_and_ignores_invalid_or_out_of_reach()
    {
        let dir = tempfile::tempdir().unwrap();
        let yaml = format!(
            r#"schema_version: {COMPANY_SCHEMA_VERSION}
company: acme
procedures:
  scheduled:
    procedure: project/company-acme/procedure/evening-round
    schedule: '0 19 * * *'
  paused-subscribed:
    procedure: project/company-acme/procedure/on-invoice
    subscriptions: ['erpnext.invoice.*']
    enabled: false
  shared-routine:
    procedure: erpnext/procedure/ask-about-the-day
    schedule: '0 19 * * *'
  missing-trigger:
    procedure: project/company-acme/procedure/no-trigger
  bad-cron:
    procedure: project/company-acme/procedure/bad-cron
    schedule: '60 19 * * *'
  other-company:
    procedure: project/company-other/procedure/foreign
    schedule: '0 9 * * *'
  system-proc:
    procedure: system/procedure/forbidden
    schedule: '0 9 * * *'
  non-procedure:
    procedure: project/company-acme/policy/not-a-proc
    schedule: '0 9 * * *'
connectors:
  public-web:
    kind: website
    handle: '@help'
    admit: public_visitors
    procedure: project/company-acme/procedure/visitor-desk
  internal-slack:
    kind: slack
    handle: '@office'
    admit: members
    procedure: project/company-acme/procedure/ignored-internal
helpdesk:
  procedure: project/company-acme/procedure/default-desk
email_responders:
  support:
    procedure: project/company-acme/procedure/mail-author
    reviewer_procedure: project/company-acme/procedure/mail-review
  foreign-mail:
    procedure: project/company-other/procedure/mail-foreign
"#
        );
        std::fs::write(dir.path().join(COMPANY_DOCUMENT), yaml).unwrap();

        let referenced = company_referenced_procedures(dir.path(), &acme()).unwrap();
        let expected: BTreeSet<SnippetId> = [
            "project/company-acme/procedure/evening-round",
            "project/company-acme/procedure/on-invoice",
            "erpnext/procedure/ask-about-the-day",
            "project/company-acme/procedure/visitor-desk",
            "project/company-acme/procedure/default-desk",
            "project/company-acme/procedure/mail-author",
            "project/company-acme/procedure/mail-review",
        ]
        .into_iter()
        .map(|id| SnippetId::parse(id).unwrap())
        .collect();
        assert_eq!(referenced, expected);

        // Mismatched company key returns no references.
        let other = ProjectSlug::parse("other").unwrap();
        assert!(
            company_referenced_procedures(dir.path(), &other)
                .unwrap()
                .is_empty()
        );

        // Older supported schema version upcycles in memory.
        let baseline = LayerKind::Company.baseline_schema_version();
        std::fs::write(
            dir.path().join(COMPANY_DOCUMENT),
            format!(
                "schema_version: {baseline}\ncompany: acme\nprocedures:\n  round:\n    procedure: project/company-acme/procedure/evening-round\n    schedule: '0 19 * * *'\n"
            ),
        )
        .unwrap();
        assert_eq!(
            company_referenced_procedures(dir.path(), &acme()).unwrap(),
            BTreeSet::from([
                SnippetId::parse("project/company-acme/procedure/evening-round").unwrap()
            ])
        );

        // Symlinked company.yaml is refused fail-closed.
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("outside.yaml");
        std::fs::write(&target, COMPANY_YAML).unwrap();
        std::fs::remove_file(dir.path().join(COMPANY_DOCUMENT)).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(COMPANY_DOCUMENT)).unwrap();
        assert!(matches!(
            company_referenced_procedures(dir.path(), &acme()),
            Err(ConfigError::LinkedCompanyDocument { .. })
        ));
    }
}
