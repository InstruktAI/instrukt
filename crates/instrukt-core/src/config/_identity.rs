//! What a committed project layer declares (`project/instrukt/spec/domain/configuration`):
//! a company repository's identity — its key after `company-` and the name
//! people write the company by, `company_name` — and any project layer's
//! catalog-initialization metadata ([`CatalogOwner`]).

use serde_yaml_ng::Value;

use super::_error::FindingKind;
use super::_schema::KeyFinding;
use crate::ids::ProjectSlug;

/// The project-layer key that holds the name people write the company by.
pub const COMPANY_NAME_KEY: &str = "company_name";

/// The prefix generation gives a company's repository (`company-<key>`).
const REPOSITORY_PREFIX: &str = "company-";

/// The company key (`<key>`) derived from a company repository slug
/// (`company-<key>`), or `None` when `slug` does not carry that prefix or the
/// remainder is not a valid slug.
pub fn company_key_from_repository(slug: &ProjectSlug) -> Option<ProjectSlug> {
    slug.as_str()
        .strip_prefix(REPOSITORY_PREFIX)
        .and_then(|key| ProjectSlug::parse(key).ok())
}

/// The name people write a company by: one line of text that is not blank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyName(String);

impl CompanyName {
    /// `text` as a company's name, or why it is none.
    pub fn parse(text: &str) -> Result<Self, CompanyNameError> {
        if text.contains(['\n', '\r']) {
            Err(CompanyNameError::MoreThanOneLine)
        } else if text.trim().is_empty() {
            Err(CompanyNameError::Blank)
        } else {
            Ok(Self(text.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::str::FromStr for CompanyName {
    type Err = CompanyNameError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

impl std::fmt::Display for CompanyName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl serde::Serialize for CompanyName {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for CompanyName {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// Why a text is no company's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CompanyNameError {
    #[error("a company's name is the one line people write the company by; this one is blank")]
    Blank,
    #[error(
        "a company's name is the one line people write the company by; this one holds a line break"
    )]
    MoreThanOneLine,
}

/// The company a company repository belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyIdentity {
    /// The company's key: the repository's `project` after `company-`.
    pub key: ProjectSlug,
    /// The name people write the company by.
    pub name: CompanyName,
}

/// Why a project-layer document declares no company identity. Each names
/// the key and its repair, an `instrukt config patch` of the project layer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdentityFinding {
    #[error(
        "the repository has no project layer `instrukt.yaml` declaring its company identity; add one with `project: company-<key>` and `company_name` (`instrukt config patch`)"
    )]
    NoProjectLayer,
    #[error("the project layer `instrukt.yaml` cannot be read as YAML ({0})")]
    Unreadable(String),
    #[error(
        "`project` does not have the form `company-<key>` with a key of a company key's grammar, so the repository declares no company identity; set it with `instrukt config patch`"
    )]
    Key,
    #[error(
        "`company_name`, the name people write the company by, is missing, so the repository declares no company identity; set it with `instrukt config patch`"
    )]
    NameMissing,
    #[error("`company_name` is invalid: {0}; set it with `instrukt config patch`")]
    Name(CompanyNameError),
    #[error(
        "`company_name` is not text; set the name people write the company by with `instrukt config patch`"
    )]
    NameNotText,
}

/// The company identity the project-layer document `document` (its bytes,
/// `None` when the repository has none) declares, or the finding that it
/// declares none. The only source of the key and the name a company plugin
/// rendering takes.
pub fn company_identity(document: Option<&[u8]>) -> Result<CompanyIdentity, IdentityFinding> {
    let bytes = document.ok_or(IdentityFinding::NoProjectLayer)?;
    let value: Value = serde_yaml_ng::from_slice(bytes)
        .map_err(|error| IdentityFinding::Unreadable(error.to_string()))?;
    identity_of(&value)
}

/// The catalog-initialization metadata a non-company project layer
/// declares (`project/instrukt/spec/domain/configuration`, Shipped skill
/// values and committed metadata): its `project` slug and the owner segment
/// of its committed `github.repository`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogOwner {
    pub project: ProjectSlug,
    pub owner: String,
}

/// Why a project-layer document declares no catalog-initialization metadata.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogOwnerFinding {
    #[error("the repository has no project layer `instrukt.yaml`")]
    NoProjectLayer,
    #[error("the project layer `instrukt.yaml` cannot be read as YAML ({0})")]
    Unreadable(String),
    #[error("the project layer declares no valid `project` slug")]
    Project,
    #[error("the project layer declares no `github.repository`")]
    RepositoryMissing,
    #[error("`github.repository: {0}` is not `<owner>/<repo>`")]
    Repository(String),
}

/// The catalog-initialization metadata the project-layer document
/// `document` (its bytes, `None` when the repository has none) declares, or
/// the finding that it declares none. The repository is judged by the one
/// `<owner>/<repo>` rule every reader of `github.repository` applies.
pub fn catalog_owner(document: Option<&[u8]>) -> Result<CatalogOwner, CatalogOwnerFinding> {
    let bytes = document.ok_or(CatalogOwnerFinding::NoProjectLayer)?;
    let value: Value = serde_yaml_ng::from_slice(bytes)
        .map_err(|error| CatalogOwnerFinding::Unreadable(error.to_string()))?;
    let project = value
        .get("project")
        .and_then(Value::as_str)
        .and_then(|project| ProjectSlug::parse(project).ok())
        .ok_or(CatalogOwnerFinding::Project)?;
    let configured = value
        .get("github")
        .and_then(|github| github.get("repository"))
        .ok_or(CatalogOwnerFinding::RepositoryMissing)?;
    let text = configured.as_str();
    let valid = text.filter(|text| crate::github::owner_repo(text).is_some());
    let repository = valid.ok_or_else(|| {
        CatalogOwnerFinding::Repository(
            text.map_or_else(|| format!("{configured:?}"), str::to_owned),
        )
    })?;
    // The one rule admitted `<owner>/<repo>`: the owner is what precedes `/`.
    let owner = repository
        .split_once('/')
        .map_or(repository, |(owner, _)| owner)
        .to_owned();
    Ok(CatalogOwner { project, owner })
}

/// The company identity of a parsed project-layer document.
pub(crate) fn identity_of(value: &Value) -> Result<CompanyIdentity, IdentityFinding> {
    let key = value
        .get("project")
        .and_then(Value::as_str)
        .and_then(|project| project.strip_prefix(REPOSITORY_PREFIX))
        .and_then(|key| ProjectSlug::parse(key).ok())
        .ok_or(IdentityFinding::Key)?;
    let name = match value.get(COMPANY_NAME_KEY) {
        None | Some(Value::Null) => return Err(IdentityFinding::NameMissing),
        Some(Value::String(text)) => CompanyName::parse(text).map_err(IdentityFinding::Name)?,
        Some(_) => return Err(IdentityFinding::NameNotText),
    };
    Ok(CompanyIdentity { key, name })
}

/// The project layer `value`'s findings about the company identity: in a
/// company repository, the absence of one, attached to `project` or
/// `company_name` (`FindingKind::NoCompanyIdentity`) so it withholds the
/// home's event responses alone; elsewhere, a `company_name` with no company
/// repository to name.
pub(super) fn findings(value: &Value) -> Vec<KeyFinding> {
    let company_repository = value.get("company_repository").and_then(Value::as_bool) == Some(true);
    if company_repository {
        return match identity_of(value) {
            Ok(_) => Vec::new(),
            Err(finding) => {
                let key = match finding {
                    IdentityFinding::Key => "project",
                    _ => COMPANY_NAME_KEY,
                };
                vec![KeyFinding::new(
                    key,
                    FindingKind::NoCompanyIdentity,
                    format!(
                        "a company repository declares its company identity, and event responses are withheld until it does: {finding}"
                    ),
                )]
            }
        };
    }
    match value.get(COMPANY_NAME_KEY) {
        None | Some(Value::Null) => Vec::new(),
        Some(_) => vec![KeyFinding::new(
            COMPANY_NAME_KEY,
            FindingKind::InvalidValue,
            "is valid only beside `company_repository: true`; remove it or declare the repository a company's",
        )],
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CatalogOwner, CatalogOwnerFinding, CompanyIdentity, CompanyName, CompanyNameError,
        IdentityFinding, catalog_owner, company_identity, findings,
    };
    use crate::config::FindingKind;
    use crate::ids::ProjectSlug;

    fn value(text: &str) -> serde_yaml_ng::Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn a_company_layer_declares_its_key_and_name() {
        assert_eq!(
            company_identity(Some(
                format!("schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme Inc\n", crate::config::PROJECT_SCHEMA_VERSION).as_bytes()
            )),
            Ok(CompanyIdentity {
                key: ProjectSlug::parse("acme").unwrap(),
                name: CompanyName::parse("Acme Inc").unwrap(),
            })
        );
    }

    #[test]
    fn no_layer_a_project_without_the_prefix_or_no_name_declares_no_identity() {
        assert_eq!(company_identity(None), Err(IdentityFinding::NoProjectLayer));
        assert_eq!(
            company_identity(Some(b"project: acme\ncompany_name: Acme\n")),
            Err(IdentityFinding::Key)
        );
        assert_eq!(
            company_identity(Some(b"project: company-\ncompany_name: Acme\n")),
            Err(IdentityFinding::Key)
        );
        assert_eq!(
            company_identity(Some(b"project: company-acme\n")),
            Err(IdentityFinding::NameMissing)
        );
        assert_eq!(
            company_identity(Some(b"project: company-acme\ncompany_name: \"  \"\n")),
            Err(IdentityFinding::Name(CompanyNameError::Blank))
        );
    }

    #[test]
    fn a_company_repository_without_identity_is_a_finding_against_identity_keys() {
        let found = findings(&value(
            "schema_version: 10\nproject: company-acme\ncompany_repository: true\n",
        ));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "company_name");
        assert_eq!(found[0].kind, FindingKind::NoCompanyIdentity);

        let bad_slug = findings(&value(
            "schema_version: 10\nproject: acme\ncompany_repository: true\ncompany_name: Acme\n",
        ));
        assert_eq!(bad_slug.len(), 1);
        assert_eq!(bad_slug[0].key, "project");
        assert_eq!(bad_slug[0].kind, FindingKind::NoCompanyIdentity);

        assert!(
            findings(&value(
                "project: company-acme\ncompany_repository: true\ncompany_name: Acme\n"
            ))
            .is_empty()
        );
    }

    #[test]
    fn a_company_name_without_a_company_repository_is_a_finding_naming_it() {
        let found = findings(&value("project: demo\ncompany_name: Acme\n"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "company_name");
        assert!(findings(&value("project: demo\n")).is_empty());
    }

    #[test]
    fn company_names_are_one_line_that_is_not_blank() {
        assert_eq!(CompanyName::parse("  "), Err(CompanyNameError::Blank));
        assert_eq!(
            CompanyName::parse("Acme\nInc"),
            Err(CompanyNameError::MoreThanOneLine)
        );
    }

    #[test]
    fn a_project_layer_with_a_github_repository_declares_its_catalog_owner() {
        assert_eq!(
            catalog_owner(Some(b"project: demo\ngithub:\n  repository: acme/demo\n")),
            Ok(CatalogOwner {
                project: ProjectSlug::parse("demo").unwrap(),
                owner: "acme".to_owned(),
            })
        );
    }

    #[test]
    fn a_missing_project_layer_declares_no_catalog_owner() {
        assert_eq!(
            catalog_owner(None),
            Err(CatalogOwnerFinding::NoProjectLayer)
        );
    }

    #[test]
    fn a_project_layer_without_a_project_slug_declares_no_catalog_owner() {
        assert_eq!(
            catalog_owner(Some(b"github:\n  repository: acme/demo\n")),
            Err(CatalogOwnerFinding::Project)
        );
    }

    #[test]
    fn a_project_layer_without_a_github_repository_declares_no_catalog_owner() {
        assert_eq!(
            catalog_owner(Some(b"project: demo\n")),
            Err(CatalogOwnerFinding::RepositoryMissing)
        );
    }

    #[test]
    fn company_key_from_repository_strips_prefix_and_validates_slug() {
        let repo = ProjectSlug::parse("company-acme").unwrap();
        assert_eq!(
            super::company_key_from_repository(&repo),
            Some(ProjectSlug::parse("acme").unwrap())
        );
        let plain = ProjectSlug::parse("acme").unwrap();
        assert_eq!(super::company_key_from_repository(&plain), None);
        let empty = ProjectSlug::parse("company-").unwrap();
        assert_eq!(super::company_key_from_repository(&empty), None);
    }

    #[test]
    fn a_project_layer_with_a_malformed_github_repository_carries_the_configured_value() {
        assert_eq!(
            catalog_owner(Some(b"project: demo\ngithub:\n  repository: ../x\n")),
            Err(CatalogOwnerFinding::Repository("../x".to_owned()))
        );
    }
}
