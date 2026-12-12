//! What a repository root's `instrukt.yaml` is, decided from its bytes
//! alone (`project/instrukt/spec/feature/publication/agent-entrypoints`,
//! "What makes a repository a company home").
//!
//! The caller reads the bytes from the view its operation works on — the
//! index a commit is made from, or the working tree — so the decision is
//! the view's and never the physical root's.

use serde_yaml_ng::Value;

use crate::ids::ProjectSlug;

/// What a repository root holds as `instrukt.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootDocument {
    /// No root `instrukt.yaml`.
    Absent,
    /// A project layer, with the slug it declares (`None` when it declares
    /// none) and whether it declares the repository a company's
    /// (`company_repository: true`).
    ProjectLayer {
        slug: Option<ProjectSlug>,
        company_repository: bool,
    },
    /// A document that cannot be read: no YAML mapping, or a name that is
    /// not a valid name. Why, as a sentence.
    Unreadable(String),
}

/// Classifies the root document whose bytes are `bytes` (`None` when the
/// root holds none): a mapping is the project layer, which declares the
/// repository a company's with `company_repository: true`.
pub fn classify_root(bytes: Option<&[u8]>) -> RootDocument {
    let Some(bytes) = bytes else {
        return RootDocument::Absent;
    };
    let value: Value = match serde_yaml_ng::from_slice(bytes) {
        Ok(value) => value,
        Err(error) => return RootDocument::Unreadable(format!("it is not YAML: {error}")),
    };
    let Value::Mapping(map) = value else {
        return RootDocument::Unreadable("it is not a YAML mapping".to_owned());
    };
    let name = |key: &str| -> Result<Option<ProjectSlug>, String> {
        match map.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => ProjectSlug::parse(text)
                .map(Some)
                .map_err(|error| format!("its `{key}` is not a valid name: {error}")),
            Some(_) => Err(format!("its `{key}` is not a name")),
        }
    };
    let company_repository = || -> Result<bool, String> {
        match map.get("company_repository") {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(declared)) => Ok(*declared),
            Some(_) => Err("its `company_repository` is not a boolean".to_owned()),
        }
    };
    match (name("project"), company_repository()) {
        (Ok(slug), Ok(company_repository)) => RootDocument::ProjectLayer {
            slug,
            company_repository,
        },
        (Err(reason), _) | (_, Err(reason)) => RootDocument::Unreadable(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_other_mapping_is_the_project_layer() {
        assert_eq!(
            classify_root(Some(
                format!(
                    "schema_version: {}\nproject: demo\n",
                    crate::config::PROJECT_SCHEMA_VERSION
                )
                .as_bytes()
            )),
            RootDocument::ProjectLayer {
                slug: Some(ProjectSlug::parse("demo").unwrap()),
                company_repository: false,
            }
        );
    }

    #[test]
    fn a_project_layer_declaring_company_repository_is_a_companys_repository() {
        assert_eq!(
            classify_root(Some(
                format!(
                    "schema_version: {}\nproject: company-acme\ncompany_repository: true\n",
                    crate::config::PROJECT_SCHEMA_VERSION
                )
                .as_bytes()
            )),
            RootDocument::ProjectLayer {
                slug: Some(ProjectSlug::parse("company-acme").unwrap()),
                company_repository: true,
            }
        );
    }

    #[test]
    fn company_repository_false_is_a_project() {
        assert_eq!(
            classify_root(Some(b"project: demo\ncompany_repository: false\n")),
            RootDocument::ProjectLayer {
                slug: Some(ProjectSlug::parse("demo").unwrap()),
                company_repository: false,
            }
        );
    }

    #[test]
    fn a_company_repository_that_is_no_boolean_is_unreadable() {
        let RootDocument::Unreadable(reason) =
            classify_root(Some(b"project: demo\ncompany_repository: \"yes\"\n"))
        else {
            panic!("a non-boolean company_repository must be unreadable");
        };
        insta::assert_snapshot!("company_repository_not_a_boolean", reason);
    }

    #[test]
    fn no_document_is_absent() {
        assert_eq!(classify_root(None), RootDocument::Absent);
    }

    #[test]
    fn bytes_that_are_no_mapping_are_unreadable() {
        assert!(matches!(
            classify_root(Some(b"[: no")),
            RootDocument::Unreadable(_)
        ));
    }
}
