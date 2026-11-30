//! Delivered-body admission and prepared reference slots for standalone outputs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::_finding::{Finding, FindingCode};
use super::_refs::{self, Slot, SlotSection};
use super::_render::{resolve_values, splice, strip_required_reads};
use super::{
    Corpus, DocsError, DomainIndex, Lens, Listing, Position, PositionIndex, PositionSchema,
    RefTarget, SourceFile, Values, View,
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
}

/// The declared source boundary; references cannot extend it.
#[derive(Debug, Clone)]
pub enum StandaloneBody {
    Domain(DomainBody),
    Company {
        base: StandalonePosition,
        project: Box<StandalonePosition>,
        slug: ProjectSlug,
    },
}

impl StandaloneBody {
    pub fn positions(&self) -> Vec<&StandalonePosition> {
        match self {
            Self::Domain(body) => vec![&body.layer],
            Self::Company { base, project, .. } => vec![base, project.as_ref()],
        }
    }

    fn project(&self) -> Option<&ProjectSlug> {
        match self {
            Self::Domain(_) => None,
            Self::Company { slug, .. } => Some(slug),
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
    for position in &positions {
        for id in position.index.expanded() {
            walk.follow(
                id,
                &PathBuf::from(position.position.dir()).join(super::INDEX_FILE),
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
                    && matches!(s.view(Lens::Current), View::Visible { .. })
                    && s.current().frontmatter().entry.activation_trigger.is_some()
            })
            .map(|s| s.id());
        for id in position.index.listed().iter().chain(triggers) {
            walk.follow(
                id,
                &PathBuf::from(position.position.dir()).join(super::INDEX_FILE),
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

    fn follow(&mut self, id: &SnippetId, from: &Path) {
        if self.stack.contains(id) {
            self.refused(from, id.as_str(), "cyclic prerequisite");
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
        self.stack.push(id.clone());
        let path = version.path();
        let body = version.lens_body(Lens::Current);
        let slots = _refs::slots(&body);
        self.findings
            .extend(super::unsupported_directives(path, &body));
        if let Some((owner, folder)) = super::_schema::folder_of(path) {
            let effective = self.schemas.effective(&owner, snippet.taxonomy(), &folder);
            super::_validate::check_structure(
                snippet.taxonomy(),
                &effective,
                version,
                &mut self.findings,
            );
        }
        for read in super::body_required_reads(&body, self.corpus.project()) {
            match read.target {
                Some(RefTarget::Snippet(nested)) => self.follow(&nested, path),
                Some(RefTarget::Domain(domain)) => {
                    if let Some(owner) = self
                        .positions
                        .iter()
                        .find(|p| p.position.domain().as_ref() == Some(&domain))
                    {
                        for nested in owner.index.expanded() {
                            self.follow(nested, path);
                        }
                    } else {
                        self.refused(path, &read.raw, "outside the declared body");
                    }
                }
                _ => self.refused(path, &read.raw, "invalid prerequisite"),
            }
        }
        if !version.frontmatter_valid() {
            self.findings
                .push(Finding::new(path, FindingCode::FrontmatterInvalid, None));
        }
        for (code, value) in super::_frontmatter::check(
            &version.frontmatter().raw,
            version.frontmatter_text(),
            Some(snippet.taxonomy()),
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default(),
        ) {
            self.findings.push(Finding::new(path, code, value));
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
