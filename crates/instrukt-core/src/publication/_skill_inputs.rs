//! Explicit CI skill bodies captured through the ordinary source owner.

use std::path::Path;

use super::_source::Committed;
use super::{PublicationError, company_base_source};
use crate::config::{CONFIG_FILE_NAME, RootDocument, classify_root};
use crate::docs::{
    CompanyBody, DomainBody, Finding, FindingCode, Position, SourceFile, StandaloneBody,
};
use crate::ids::DomainName;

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
                .file(&format!("{}/{}", position.dir(), crate::docs::INDEX_FILE))
                .is_none()
        {
            continue;
        }
        match parts(tree, &position).and_then(|(index, schema, sources)| {
            DomainBody::parse(domain.clone(), index, schema, sources)
        }) {
            Ok(body) if body.index().skill => {
                inputs.bodies.push(StandaloneBody::Domain(Box::new(body)))
            }
            Ok(_) => inputs.disabled.push(domain),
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
                file: super::_company_base::ROOT.into(),
                reason: error.to_string(),
            })?;
            let base = DomainBody::parse(
                base.domain().clone(),
                Some(base.index_text()),
                None,
                base.sources().to_vec(),
            )
            .map(|body| body.with_schema(base.schema().cloned()));
            let company = base.and_then(|base| {
                let (index, schema, sources) = parts(tree, &Position::Project)?;
                CompanyBody::parse(base, slug, index, schema, sources)
            });
            match company {
                Ok(company) => inputs
                    .bodies
                    .push(StandaloneBody::Company(Box::new(company))),
                Err(found) => inputs.findings.extend(found),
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

/// What the view holds of one position: its index text, its schema text and
/// its sources.
type Parts<'t> = (Option<&'t str>, Option<&'t str>, Vec<SourceFile>);

/// The index and schema text and the sources the view holds of `position`,
/// or the finding that its index or schema is not UTF-8.
fn parts<'t>(tree: &'t Committed, position: &Position) -> Result<Parts<'t>, Vec<Finding>> {
    let prefix = format!("{}/", position.dir());
    let text = |name: &str| {
        tree.file(&format!("{prefix}{name}"))
            .map(std::str::from_utf8)
            .transpose()
    };
    let (Ok(index), Ok(schema)) = (
        text(crate::docs::INDEX_FILE),
        text(crate::docs::SCHEMA_FILE),
    ) else {
        return Err(vec![Finding::new(
            &prefix,
            FindingCode::SkillSource,
            Some("index or schema is not UTF-8".into()),
        )]);
    };
    let sources = tree
        .doc_sources()
        .into_iter()
        .filter(|s| s.path.starts_with(&prefix))
        .collect();
    Ok((index, schema, sources))
}
