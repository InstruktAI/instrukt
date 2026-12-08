//! Delivered-body admission and prepared reference slots for standalone outputs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::_finding::{Finding, FindingCode};
use super::_refs::{self, Slot, SlotSection};
use super::_render::{resolve_values, splice, strip_required_reads};
use super::{
    Corpus, DocsError, DomainIndex, Lens, Listing, Position, PositionIndex, PositionSchema,
    RefTarget, SourceFile, Values, Version, View, Visibility,
};
use crate::config::SkillValues;
use crate::ids::{DomainName, ProjectSlug, SnippetId};

/// An explicit ordinary source layer, with its owning index and schema.
#[derive(Debug, Clone)]
pub struct StandalonePosition {
    pub position: Position,
    pub index: PositionIndex,
    pub schema: Option<PositionSchema>,
    pub sources: Vec<SourceFile>,
    index_text: String,
}

impl StandalonePosition {
    /// Decode owner types from supplied source bytes, with no filesystem fallback.
    /// `project` is the slug owning a project position's identities.
    pub fn parse(
        position: Position,
        project: Option<&ProjectSlug>,
        index: Option<&str>,
        schema: Option<&str>,
        sources: Vec<SourceFile>,
    ) -> Result<Self, Vec<Finding>> {
        let (index, index_text) = decode_index(&position, project, index, &sources, |text| {
            PositionIndex::parse(&position, text)
        })?;
        let schema = decode_schema(&position, schema)?;
        Ok(Self {
            position,
            index,
            schema,
            sources,
            index_text,
        })
    }
}

/// A position's index decoded by `typed`, with its text; or the index owner's
/// findings when it is missing or does not decode. The owner explains an
/// undecodable index in detail, with the same findings ordinary validation
/// reports.
fn decode_index<I>(
    position: &Position,
    project: Option<&ProjectSlug>,
    index: Option<&str>,
    sources: &[SourceFile],
    typed: impl FnOnce(&str) -> Result<I, serde_yaml_ng::Error>,
) -> Result<(I, String), Vec<Finding>> {
    let path = PathBuf::from(position.dir()).join(super::INDEX_FILE);
    let Some(text) = index else {
        return Err(vec![Finding::new(
            path,
            FindingCode::SkillSource,
            Some("required position index is missing".into()),
        )]);
    };
    let decoded = typed(text).map_err(|err| {
        let corpus = Corpus::from_sources(project.cloned(), None, sources.iter().cloned());
        match super::position_index_findings(&corpus, position, text, &BTreeMap::new()) {
            Ok(found) if !found.is_empty() => found,
            _ => vec![Finding::new(
                &path,
                FindingCode::IndexInvalid,
                Some(err.to_string()),
            )],
        }
    })?;
    Ok((decoded, text.to_owned()))
}

/// A position's optional schema, or the finding that it does not decode.
fn decode_schema(
    position: &Position,
    schema: Option<&str>,
) -> Result<Option<PositionSchema>, Vec<Finding>> {
    schema
        .map(PositionSchema::parse)
        .transpose()
        .map_err(|err| {
            vec![Finding::new(
                PathBuf::from(position.dir()).join(super::SCHEMA_FILE),
                FindingCode::SchemaInvalid,
                Some(err.to_string()),
            )]
        })
}

/// A domain position's declared body: the domain, its domain index, and the
/// ordinary layer they were decoded from. Only a domain position is one.
#[derive(Debug, Clone)]
pub struct DomainBody {
    domain: DomainName,
    index: DomainIndex,
    layer: StandalonePosition,
}

impl DomainBody {
    /// Decode the domain `domain`'s layer from supplied source bytes, with no
    /// filesystem fallback.
    pub fn parse(
        domain: DomainName,
        index: Option<&str>,
        schema: Option<&str>,
        sources: Vec<SourceFile>,
    ) -> Result<Self, Vec<Finding>> {
        let position = Position::Domain(domain.clone());
        let (index, index_text) =
            decode_index(&position, None, index, &sources, DomainIndex::parse)?;
        let schema = decode_schema(&position, schema)?;
        let layer = StandalonePosition {
            position,
            index: PositionIndex::Domain(index.clone()),
            schema,
            sources,
            index_text,
        };
        Ok(Self {
            domain,
            index,
            layer,
        })
    }

    pub fn domain(&self) -> &DomainName {
        &self.domain
    }

    pub fn index(&self) -> &DomainIndex {
        &self.index
    }

    /// This body with `schema`, as a release supplies it already decoded.
    pub fn with_schema(mut self, schema: Option<PositionSchema>) -> Self {
        self.layer.schema = schema;
        self
    }
}

/// A company's body: a domain base, then the project layer its slug owns.
#[derive(Debug, Clone)]
pub struct CompanyBody {
    base: DomainBody,
    project: StandalonePosition,
    slug: ProjectSlug,
}

impl CompanyBody {
    /// Decode the company `slug`'s project layer from source bytes, behind `base`.
    pub fn parse(
        base: DomainBody,
        slug: ProjectSlug,
        index: Option<&str>,
        schema: Option<&str>,
        sources: Vec<SourceFile>,
    ) -> Result<Self, Vec<Finding>> {
        let project =
            StandalonePosition::parse(Position::Project, Some(&slug), index, schema, sources)?;
        Ok(Self {
            base,
            project,
            slug,
        })
    }

    pub fn base(&self) -> &DomainBody {
        &self.base
    }
    pub fn project(&self) -> &StandalonePosition {
        &self.project
    }
    pub fn slug(&self) -> &ProjectSlug {
        &self.slug
    }
}

/// The declared source boundary; references cannot extend it.
#[derive(Debug, Clone)]
pub enum StandaloneBody {
    Domain(Box<DomainBody>),
    Company(Box<CompanyBody>),
}

impl StandaloneBody {
    pub fn positions(&self) -> Vec<&StandalonePosition> {
        match self {
            Self::Domain(body) => vec![&body.layer],
            Self::Company(company) => vec![&company.base.layer, &company.project],
        }
    }

    fn project(&self) -> Option<&ProjectSlug> {
        match self {
            Self::Domain(_) => None,
            Self::Company(company) => Some(&company.slug),
        }
    }
}

pub struct StandaloneRequest<'a> {
    pub body: &'a StandaloneBody,
    pub values: &'a SkillValues,
}

/// Current prose and structured slots, before output locations are assigned.
#[derive(Debug, Clone)]
pub struct StandaloneDocument {
    pub id: SnippetId,
    pub position: Position,
    pub path: PathBuf,
    /// The current-contract body, frontmatter removed: what outputs carry.
    pub body: String,
    /// The version body the body was read from, for unit lineage.
    pub source: String,
    slots: Vec<Slot>,
}

impl StandaloneDocument {
    /// Resolve only structured references, then substitute static values.
    /// `location` supplies destinations relative to this output file.
    pub fn render(
        &self,
        values: &SkillValues,
        strip_reads: bool,
        mut location: impl FnMut(&RefTarget) -> String,
    ) -> Result<String, DocsError> {
        let replacements = self
            .slots
            .iter()
            .filter_map(|slot| {
                let target = slot.reference.target.as_ref()?;
                Some((
                    slot.span.clone(),
                    format!("[{}]({})", slot.reference.raw, location(target)),
                ))
            })
            .collect();
        let body = splice(&self.body, replacements);
        let body = if strip_reads {
            strip_required_reads(&body)
        } else {
            body
        };
        resolve_values(&body, &Values::skill(values)).map(|(text, _)| text)
    }
}

/// `text` with each configured-value directive replaced by its value from
/// the shipped skill value set: how a compressed unit a skill holds in place
/// of its source receives the same generic values.
pub fn resolve_skill_values(text: &str, values: &SkillValues) -> Result<String, DocsError> {
    resolve_values(text, &Values::skill(values)).map(|(text, _)| text)
}

/// A successful complete selection, with baseline order distinct from packaging.
#[derive(Debug, Clone)]
pub struct StandaloneSelection {
    pub expanded: Vec<SnippetId>,
    pub documents: BTreeMap<SnippetId, StandaloneDocument>,
    pub listed: Vec<Listing>,
}

/// Admit a complete declared body before any renderer can remove its references.
pub fn admit_standalone(
    request: &StandaloneRequest<'_>,
) -> Result<StandaloneSelection, Vec<Finding>> {
    let positions = request.body.positions();
    let sources = positions.iter().flat_map(|p| p.sources.iter().cloned());
    let corpus = Corpus::from_sources(request.body.project().cloned(), None, sources);
    let indexes = positions
        .iter()
        .filter_map(|p| Some((p.position.domain()?, p.index.clone())))
        .collect();
    let mut schemas = super::_schema::Schemas::default();
    let mut findings = Vec::new();
    for position in &positions {
        if let Some(schema) = &position.schema {
            schemas.insert(position.position.clone(), schema.clone());
        }
        match super::position_index_findings(
            &corpus,
            &position.position,
            &position.index_text,
            &indexes,
        ) {
            Ok(found) => findings.extend(found),
            Err(error) => findings.push(Finding::new(
                position.position.dir(),
                FindingCode::SkillSource,
                Some(error.to_string()),
            )),
        }
    }
    findings.extend(schemas.findings());
    let mut walk = Walk {
        corpus: &corpus,
        positions: &positions,
        schemas: &schemas,
        values: request.values,
        stack: Vec::new(),
        seen: BTreeSet::new(),
        order: Vec::new(),
        documents: BTreeMap::new(),
        findings,
    };
    let is_local = |id: &SnippetId| -> bool {
        corpus.snippet(id).is_some_and(|snippet| {
            matches!(
                snippet.view(Lens::Current),
                View::Visible { version, .. }
                    if valid_visibility(version) == Some(Visibility::Local)
            )
        })
    };
    for position in &positions {
        for id in position.index.expanded() {
            if is_local(id) {
                continue;
            }
            walk.follow(
                id,
                &PathBuf::from(position.position.dir()).join(super::INDEX_FILE),
                None,
            );
        }
    }
    let expanded = walk.order.clone();
    let mut listed = Vec::new();
    let mut listed_ids = BTreeSet::new();
    for position in &positions {
        let triggers = corpus
            .snippets()
            .iter()
            .filter(|s| {
                s.path().starts_with(position.position.dir())
                    && matches!(
                        s.view(Lens::Current),
                        View::Visible { version, .. }
                            if valid_visibility(version) != Some(Visibility::Local)
                                && version.frontmatter().entry.activation_trigger.is_some()
                    )
            })
            .map(|s| s.id());
        for id in position.index.listed().iter().chain(triggers) {
            if is_local(id) {
                continue;
            }
            walk.follow(
                id,
                &PathBuf::from(position.position.dir()).join(super::INDEX_FILE),
                None,
            );
            if expanded.contains(id) || !listed_ids.insert(id.clone()) {
                continue;
            }
            if let Some(snippet) = corpus.snippet(id) {
                let fm = snippet.current().frontmatter();
                listed.push(Listing {
                    id: id.clone(),
                    description: fm.description.clone().unwrap_or_default(),
                    trigger: fm.entry.activation_trigger.clone(),
                });
            }
        }
    }
    for document in walk.documents.values() {
        for slot in document
            .slots
            .iter()
            .filter(|s| s.section == SlotSection::SeeAlso)
        {
            let carried = match &slot.reference.target {
                Some(RefTarget::Snippet(id)) => walk.documents.contains_key(id),
                Some(RefTarget::Domain(domain)) => positions
                    .iter()
                    .any(|p| p.position.domain().as_ref() == Some(domain)),
                _ => false,
            };
            if !carried {
                walk.findings.push(Finding::new(
                    &document.path,
                    FindingCode::SkillReference,
                    Some(format!(
                        "{}: See Also target is outside or uncarried",
                        slot.reference.raw
                    )),
                ));
            }
        }
    }
    if walk.findings.is_empty() {
        Ok(StandaloneSelection {
            expanded,
            documents: walk.documents,
            listed,
        })
    } else {
        Err(walk.findings)
    }
}

struct Walk<'a> {
    corpus: &'a Corpus,
    positions: &'a [&'a StandalonePosition],
    schemas: &'a super::_schema::Schemas,
    values: &'a SkillValues,
    stack: Vec<SnippetId>,
    seen: BTreeSet<SnippetId>,
    order: Vec<SnippetId>,
    documents: BTreeMap<SnippetId, StandaloneDocument>,
    findings: Vec<Finding>,
}

fn valid_visibility(version: &Version) -> Option<Visibility> {
    if !version.frontmatter_valid() {
        return None;
    }
    if let Some(raw_vis) = version.frontmatter().raw.get("visibility")
        && raw_vis.as_str().and_then(Visibility::parse).is_none()
    {
        return None;
    }
    Some(version.frontmatter().visibility)
}

impl Walk<'_> {
    fn refused(&mut self, path: &Path, raw: &str, reason: &str) {
        let chain = self
            .stack
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" -> ");
        self.findings.push(Finding::new(
            path,
            FindingCode::SkillReference,
            Some(format!("{raw}: {reason}; dependency chain: {chain}")),
        ));
    }

    fn follow(&mut self, id: &SnippetId, from: &Path, required_by: Option<(Visibility, &str)>) {
        if self.stack.contains(id) {
            self.refused(from, id.as_str(), "cyclic prerequisite");
            return;
        }
        if let Some((source_vis, raw)) = required_by
            && let Some(snippet) = self.corpus.snippet(id)
            && let View::Visible { version, .. } = snippet.view(Lens::Current)
            && let Some(target_vis) = valid_visibility(version)
            && target_vis < source_vis
        {
            self.findings.push(Finding::new(
                from,
                FindingCode::ReferenceVisibility,
                Some(format!(
                    "{} cannot require {raw} ({})",
                    source_vis.as_str(),
                    target_vis.as_str()
                )),
            ));
            return;
        }
        if self.seen.contains(id) {
            return;
        }
        let Some(snippet) = self.corpus.snippet(id) else {
            self.refused(from, id.as_str(), "missing or outside the declared body");
            return;
        };
        let Some(position) = self
            .positions
            .iter()
            .find(|p| snippet.path().starts_with(p.position.dir()))
        else {
            self.refused(from, id.as_str(), "outside the declared body");
            return;
        };
        let View::Visible { version, .. } = snippet.view(Lens::Current) else {
            self.refused(from, id.as_str(), "pending-only prerequisite");
            return;
        };
        let source_vis = valid_visibility(version);
        if source_vis == Some(Visibility::Local) {
            return;
        }
        self.stack.push(id.clone());
        let path = version.path();
        let body = version.lens_body(Lens::Current);
        let slots = _refs::slots(&body);
        self.findings
            .extend(super::unsupported_directives(path, &body));
        super::_validate::check_document(
            self.schemas,
            snippet.taxonomy(),
            version,
            &mut self.findings,
        );
        for read in super::body_required_reads(&body, self.corpus.project()) {
            match read.target {
                Some(RefTarget::Snippet(nested)) => {
                    self.follow(
                        &nested,
                        path,
                        source_vis.map(|vis| (vis, read.raw.as_str())),
                    );
                }
                Some(RefTarget::Domain(domain)) => {
                    if let Some(owner) = self
                        .positions
                        .iter()
                        .find(|p| p.position.domain().as_ref() == Some(&domain))
                    {
                        for nested in owner.index.expanded() {
                            let label = format!("{} -> {nested}", read.raw);
                            self.follow(nested, path, source_vis.map(|vis| (vis, label.as_str())));
                        }
                    } else {
                        self.refused(path, &read.raw, "outside the declared body");
                    }
                }
                _ => self.refused(path, &read.raw, "invalid prerequisite"),
            }
        }
        for directive in super::directives(&body) {
            if let super::Directive::Config { path: key, .. } = directive
                && let Err(error) = self.values.get(&key)
            {
                self.findings.push(Finding::new(
                    path,
                    FindingCode::SkillConfig,
                    Some(format!("{key}: {error}")),
                ));
            }
        }
        self.documents.insert(
            id.clone(),
            StandaloneDocument {
                id: id.clone(),
                position: position.position.clone(),
                path: path.to_path_buf(),
                body,
                source: version.body().to_owned(),
                slots,
            },
        );
        self.stack.pop();
        self.seen.insert(id.clone());
        self.order.push(id.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn concept(path: &str, reads: &str) -> SourceFile {
        SourceFile {
            path: path.to_owned(),
            text: format!(
                "---\ndescription: A concept.\n---\n# Example — Concept\n\n## Required reads\n\n{reads}\n## What\n\n## Why\n"
            ),
        }
    }

    #[test]
    fn company_closure_reports_invalid_prerequisites_in_both_source_layers() {
        let base_path = "docs/domain/crew/concept/dependency.md";
        let project_path = "docs/project/concept/dependency.md";
        let base = DomainBody::parse(
            DomainName::parse("crew").unwrap(),
            Some("description: Crew knowledge.\n"),
            None,
            vec![concept(base_path, "- general/concept/outside\n")],
        )
        .unwrap();
        let company = CompanyBody::parse(
            base,
            ProjectSlug::parse("demo").unwrap(),
            Some("expanded: [project/demo/concept/root]\n"),
            None,
            vec![
                concept(
                    "docs/project/concept/root.md",
                    "- project/demo/concept/dependency\n",
                ),
                concept(
                    project_path,
                    "- crew/concept/dependency\n- project/demo/concept/absent\n",
                ),
            ],
        )
        .unwrap();
        let body = StandaloneBody::Company(Box::new(company));
        let values = SkillValues::shipped().unwrap();
        let Err(findings) = admit_standalone(&StandaloneRequest {
            body: &body,
            values: &values,
        }) else {
            panic!("invalid prerequisites were admitted");
        };
        assert_eq!(
            findings
                .iter()
                .map(|f| (f.code, f.path.as_path()))
                .collect::<Vec<_>>(),
            [
                (FindingCode::SkillReference, Path::new(base_path)),
                (FindingCode::SkillReference, Path::new(project_path)),
            ]
        );
    }
}
