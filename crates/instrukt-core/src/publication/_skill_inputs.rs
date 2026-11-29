//! Explicit CI skill bodies captured through the ordinary source owner.

use std::path::Path;

use super::_source::Committed;
use super::{PublicationError, company_base_source};
use crate::config::{CONFIG_FILE_NAME, RootDocument, classify_root};
use crate::docs::{Finding, FindingCode, Position, StandaloneBody, StandalonePosition};
use crate::ids::{DomainName, ProjectSlug};

/// Complete enabled bodies and present opt-outs from one repository view.
#[derive(Debug, Default)]
pub struct SkillInputs {
    pub bodies: Vec<StandaloneBody>,
    pub disabled: Vec<DomainName>,
    pub findings: Vec<Finding>,
}

/// Capture CI inputs without adding compiler assets to any ordinary reader.
pub fn standalone_inputs(root: &Path) -> Result<SkillInputs, PublicationError> {
    from_tree(&Committed::working_tree_skills(root)?)
}

pub(super) fn from_tree(tree: &Committed) -> Result<SkillInputs, PublicationError> {
    let mut inputs = SkillInputs::default();
    for link in tree
        .links()
        .filter(|path| *path == CONFIG_FILE_NAME || path.starts_with("docs/") || *path == "docs")
    {
        inputs.findings.push(Finding::new(
            link,
            FindingCode::SkillSource,
            Some("symbolic link".into()),
        ));
    }
    for domain in super::_tree::held_positions(tree).0 {
        let position = Position::of_domain(&domain);
        if !matches!(position, Position::Domain(_))
            || tree
                .file(&format!(
                    "{}/{}/{}",
                    "docs/domain",
                    domain,
                    crate::docs::INDEX_FILE
                ))
                .is_none()
        {
            continue;
        }
        match layer(tree, position, None) {
            Ok(layer) => {
                if let crate::docs::PositionIndex::Domain(index) = &layer.index {
                    if index.skill {
                        inputs.bodies.push(StandaloneBody::Domain(layer));
                    } else {
                        inputs.disabled.push(domain);
                    }
                }
            }
            Err(found) => inputs.findings.extend(found),
        }
    }
    let root = classify_root(tree.file(CONFIG_FILE_NAME));
    match root {
        RootDocument::ProjectLayer {
            company_repository: true,
            slug: Some(slug),
        } => {
            let base = company_base_source().map_err(|error| PublicationError::Rendering {
                file: "company-base".into(),
                reason: error.to_string(),
            })?;
            let position =
                Position::Domain(DomainName::parse("company-base").map_err(|error| {
                    PublicationError::Rendering {
                        file: "company-base".into(),
                        reason: error.to_string(),
                    }
                })?);
            let base = StandalonePosition::parse(
                position,
                None,
                Some(base.index_text()),
                None,
                base.sources().to_vec(),
            )
            .map(|mut position| {
                position.schema = base.schema().cloned();
                position
            });
            match (base, layer(tree, Position::Project, Some(&slug))) {
                (Ok(base), Ok(project)) => inputs.bodies.push(StandaloneBody::Company {
                    base,
                    project: Box::new(project),
                    slug,
                }),
                (base, project) => {
                    inputs.findings.extend(base.err().unwrap_or_default());
                    inputs.findings.extend(project.err().unwrap_or_default());
                }
            }
        }
        RootDocument::Unreadable(reason) => inputs.findings.push(Finding::new(
            CONFIG_FILE_NAME,
            FindingCode::SkillSource,
            Some(reason),
        )),
        RootDocument::ProjectLayer {
            company_repository: true,
            slug: None,
        } => inputs.findings.push(Finding::new(
            CONFIG_FILE_NAME,
            FindingCode::SkillSource,
            Some("company project slug is missing".into()),
        )),
        _ => {}
    }
    Ok(inputs)
}

fn layer(
    tree: &Committed,
    position: Position,
    project: Option<&ProjectSlug>,
) -> Result<StandalonePosition, Vec<Finding>> {
    let prefix = format!("{}/", position.dir());
    let text = |name: &str| {
        tree.file(&format!("{prefix}{name}"))
            .map(std::str::from_utf8)
            .transpose()
    };
    let (index, schema) = match (
        text(crate::docs::INDEX_FILE),
        text(crate::docs::SCHEMA_FILE),
    ) {
        (Ok(index), Ok(schema)) => (index, schema),
        _ => {
            return Err(vec![Finding::new(
                &prefix,
                FindingCode::SkillSource,
                Some("index or schema is not UTF-8".into()),
            )]);
        }
    };
    let sources = tree
        .doc_sources()
        .into_iter()
        .filter(|s| s.path.starts_with(&prefix))
        .collect();
    StandalonePosition::parse(position, project, index, schema, sources)
}
