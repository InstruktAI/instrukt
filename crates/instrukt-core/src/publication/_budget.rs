//! Checkout-only budget inspection through publication's global renderer.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::_agents::DESTINATIONS;
use super::_patch::Contribution;
use super::_render::{Rendering, Source, UnitText, global_file_text, kept_references};
use super::_source::{Committed, EntryIndex};
use super::_units::{self, Decision, Fallback, RepositoryUnits, UnitFinding, UnitFindingKind};
use super::{CompressionScope, PublicationError};
use crate::config::{CONFIG_FILE_NAME, OfflineDefaults, RootDocument, classify_root};
use crate::docs::{
    self, Corpus, INDEX_FILE, Lens, Position, PositionIndex, RenderContext, Rendered, Values, View,
};
use crate::ids::{DomainName, ProjectSlug, SnippetId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetEntry {
    pub runtime: String,
    pub bytes: usize,
    pub cap: usize,
}

impl BudgetEntry {
    pub fn over_budget(&self) -> bool {
        self.bytes > self.cap
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum BudgetFindingKind {
    Input(String),
    Link,
    Configuration { path: String, reason: String },
    Structural(String),
    Rendering(String),
    Unit(UnitFindingKind),
}

impl BudgetFindingKind {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Input(_) => "input",
            Self::Link => "link",
            Self::Configuration { .. } => "configuration",
            Self::Structural(_) => "structural",
            Self::Rendering(_) => "rendering-rule",
            Self::Unit(kind) => kind.code(),
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::Input(reason) | Self::Structural(reason) | Self::Rendering(reason) => {
                reason.clone()
            }
            Self::Link => {
                "is a symbolic link or lies behind one; checkout inputs are never read through one"
                    .to_owned()
            }
            Self::Configuration { path, reason } => {
                format!("configured value `{path}` cannot be resolved: {reason}")
            }
            Self::Unit(kind) => kind.detail(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct BudgetFinding {
    pub runtime: Option<String>,
    pub path: String,
    pub kind: BudgetFindingKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BudgetReport {
    pub entrypoints: Vec<BudgetEntry>,
    pub findings: Vec<BudgetFinding>,
}

impl BudgetReport {
    pub fn passed(&self) -> bool {
        self.findings.is_empty() && self.entrypoints.iter().all(|entry| !entry.over_budget())
    }
}

fn checkout_finding(path: &str, kind: BudgetFindingKind) -> BudgetFinding {
    BudgetFinding {
        runtime: None,
        path: path.to_owned(),
        kind,
    }
}

pub fn check_budget(root: &Path) -> Result<BudgetReport, PublicationError> {
    let (view, read_issues) = match Committed::working_tree_confined_docs(root) {
        Ok(view) => view,
        Err(error) => {
            return Ok(BudgetReport {
                findings: vec![checkout_finding(
                    "docs",
                    BudgetFindingKind::Input(error.to_string()),
                )],
                ..BudgetReport::default()
            });
        }
    };
    let mut found = BTreeSet::new();
    for path in view
        .links()
        .filter(|path| matches!(*path, "docs" | "docs/general"))
    {
        found.insert(checkout_finding(path, BudgetFindingKind::Link));
    }
    if view.below("docs/general/").next().is_none() && found.is_empty() && read_issues.is_empty() {
        return Ok(BudgetReport::default());
    }
    let project = match classify_root(view.file(CONFIG_FILE_NAME)) {
        RootDocument::ProjectLayer { slug, .. } => slug,
        _ => None,
    };
    let corpus = Corpus::from_sources(project.clone(), None, view.doc_sources());
    let (mut held, _) = super::_tree::held_positions(&view);
    let general =
        DomainName::parse(docs::GENERAL).map_err(|error| PublicationError::Rendering {
            file: "docs/general/index.yaml".to_owned(),
            reason: error.to_string(),
        })?;
    if !held.contains(&general) {
        held.push(general.clone());
    }
    let mut indexes = BTreeMap::new();
    let mut raw_indexes = Vec::new();
    for domain in &held {
        let position = Position::of_domain(domain);
        let file = format!("{}/{INDEX_FILE}", position.dir());
        match view.entry_index(&file) {
            EntryIndex::Linked => {
                found.insert(checkout_finding(&file, BudgetFindingKind::Link));
            }
            EntryIndex::Absent if domain == &general => {
                found.insert(checkout_finding(
                    &file,
                    BudgetFindingKind::Input("the General position has no index".to_owned()),
                ));
            }
            EntryIndex::Absent => {}
            EntryIndex::Present(bytes) => match std::str::from_utf8(bytes) {
                Err(error) => {
                    found.insert(checkout_finding(
                        &file,
                        BudgetFindingKind::Input(error.to_string()),
                    ));
                }
                Ok(text) => {
                    match PositionIndex::parse(&position, text) {
                        Ok(index) => {
                            indexes.insert(domain.clone(), index);
                        }
                        Err(error) => {
                            found.insert(checkout_finding(
                                &file,
                                BudgetFindingKind::Input(error.to_string()),
                            ));
                        }
                    }
                    raw_indexes.push((position, text));
                }
            },
        }
    }
    for (position, text) in raw_indexes {
        for finding in docs::position_index_findings(&corpus, &position, text, &indexes)? {
            found.insert(checkout_finding(
                &finding.path.display().to_string(),
                BudgetFindingKind::Structural(finding.to_string()),
            ));
        }
    }
    let units = indexes
        .get(&general)
        .is_none_or(|index| index.compression() != CompressionScope::Off);
    found.extend(
        read_issues
            .into_iter()
            .filter(|issue| units || !issue.path.starts_with("docs/_compressed/"))
            .map(|issue| checkout_finding(&issue.path, BudgetFindingKind::Input(issue.reason))),
    );
    for link in view.links() {
        let input = link == CONFIG_FILE_NAME
            || link == "docs"
            || link == "docs/general"
            || link.starts_with("docs/general/")
            || link == "docs/domain"
            || link.starts_with("docs/domain/");
        let compressed = units
            && (link == _units::PLACE
                || link.starts_with("docs/_compressed/general/")
                || link == "docs/_compressed/general"
                || link.starts_with("docs/_compressed/domain/")
                || link == "docs/_compressed/domain");
        if input || compressed {
            found.insert(checkout_finding(link, BudgetFindingKind::Link));
        }
    }
    for finding in _units::reserved_folders(&view)
        .into_iter()
        .filter(|finding| {
            finding.path.starts_with("docs/general/") || finding.path.starts_with("docs/domain/")
        })
    {
        found.insert(checkout_finding(
            &finding.path,
            BudgetFindingKind::Unit(finding.kind),
        ));
    }
    let defaults = if view.is_link(CONFIG_FILE_NAME) {
        OfflineDefaults::from_project_bytes(None)?
    } else {
        match OfflineDefaults::from_project_bytes(view.file(CONFIG_FILE_NAME)) {
            Ok(defaults) => defaults,
            Err(error) => {
                found.insert(checkout_finding(
                    CONFIG_FILE_NAME,
                    BudgetFindingKind::Input(error.to_string()),
                ));
                // Independent structural discovery can continue, but this input
                // refusal suppresses every measurement using these defaults.
                OfflineDefaults::from_project_bytes(None)?
            }
        }
    };
    // This index is transient rendering metadata. Its owner identity is never
    // published or reported, and does not gate checkout-global entries.
    let owner = project
        .clone()
        .map(Ok)
        .unwrap_or_else(|| ProjectSlug::parse("checkout"))
        .map_err(|error| PublicationError::Rendering {
            file: CONFIG_FILE_NAME.to_owned(),
            reason: error.to_string(),
        })?;
    let index = crate::index::GlobalIndex {
        snippets: Contribution::of(&owner, &corpus, &held).snippets,
        ..crate::index::GlobalIndex::default()
    };
    let mut report = BudgetReport::default();
    for destination in DESTINATIONS
        .iter()
        .filter(|destination| destination.max_bytes.is_some())
    {
        let Some(cap) = destination.max_bytes else {
            continue;
        };
        let source = CheckoutGlobal {
            view: &view,
            corpus: &corpus,
            indexes: &indexes,
            values: Values::offline(&defaults),
            runtime: destination.cli,
            units,
            findings: RefCell::new(BTreeSet::new()),
        };
        let rendering = Rendering {
            source: &source,
            project: project.as_ref(),
            index: &index,
        };
        match rendering.global_file(destination.cli, &indexes) {
            Ok(global) => {
                for reference in &global.references {
                    source.note(
                        "docs/general/index.yaml",
                        BudgetFindingKind::Rendering(format!(
                            "keeps `{reference}` for an agent program to resolve"
                        )),
                    );
                }
                if found.is_empty() && source.findings.borrow().is_empty() {
                    let copy = format!("~/.instrukt/rendered/{}.uncompressed.md", destination.cli);
                    let text = global_file_text(
                        destination.cli,
                        &global.text,
                        global.units.then(|| Path::new(&copy)),
                    )?;
                    report.entrypoints.push(BudgetEntry {
                        runtime: destination.cli.to_owned(),
                        bytes: text.len(),
                        cap,
                    });
                }
            }
            Err(error) => source.problem(error)?,
        }
        report.findings.extend(source.findings.into_inner());
    }
    report.findings.extend(found);
    report.findings.sort();
    report.findings.dedup();
    Ok(report)
}

struct CheckoutGlobal<'a> {
    view: &'a Committed,
    corpus: &'a Corpus,
    indexes: &'a BTreeMap<DomainName, PositionIndex>,
    values: Values<'a>,
    runtime: &'static str,
    units: bool,
    findings: RefCell<BTreeSet<BudgetFinding>>,
}

impl CheckoutGlobal<'_> {
    fn note(&self, path: &str, kind: BudgetFindingKind) {
        self.findings.borrow_mut().insert(BudgetFinding {
            runtime: Some(self.runtime.to_owned()),
            path: path.to_owned(),
            kind,
        });
    }

    fn refusals(&self, path: &str, rendered: &Rendered) {
        for refusal in &rendered.config_refusals {
            self.note(
                path,
                BudgetFindingKind::Configuration {
                    path: refusal.path.clone(),
                    reason: refusal.reason.clone(),
                },
            );
        }
    }
}

impl Source for CheckoutGlobal<'_> {
    fn problem(&self, error: PublicationError) -> Result<(), PublicationError> {
        match error {
            PublicationError::UnitFindings { findings } => {
                for finding in findings {
                    self.note(&finding.path, BudgetFindingKind::Unit(finding.kind));
                }
            }
            PublicationError::Rendering { file, reason } => {
                self.note(&file, BudgetFindingKind::Rendering(reason))
            }
            other => self.note(
                "docs/general/index.yaml",
                BudgetFindingKind::Input(other.to_string()),
            ),
        }
        Ok(())
    }

    fn load(
        &self,
        id: &SnippetId,
        file: &str,
    ) -> Result<Option<(Rendered, String)>, PublicationError> {
        let Some(snippet) = self.corpus.snippet(id) else {
            self.note(
                file,
                BudgetFindingKind::Rendering(format!("cannot resolve required read `{id}`")),
            );
            return Ok(None);
        };
        let path = snippet.path().display().to_string();
        if let Some(bytes) = self.view.file(&path)
            && let Err(error) = std::str::from_utf8(bytes)
        {
            self.note(&path, BudgetFindingKind::Input(error.to_string()));
            return Ok(None);
        }
        let View::Visible { version, .. } = snippet.view(Lens::Current) else {
            self.note(
                &path,
                BudgetFindingKind::Rendering(format!("`{id}` is not delivered")),
            );
            return Ok(None);
        };
        for finding in docs::unsupported_directives(version.path(), version.body()) {
            self.note(&path, BudgetFindingKind::Structural(finding.to_string()));
        }
        let cx = RenderContext {
            home: None,
            values: &self.values,
            project: self.corpus.project(),
        };
        let rendered = version
            .render(Lens::Current, &cx)
            .map_err(PublicationError::Docs)?;
        self.refusals(&path, &rendered);
        Ok(Some((rendered, path)))
    }

    fn unit(&self, id: &SnippetId) -> Result<UnitText, PublicationError> {
        if !self.units {
            return Ok(UnitText::Prose);
        }
        let Some(domain) = id.domain() else {
            return Ok(UnitText::Prose);
        };
        let Some(index) = self.indexes.get(&domain) else {
            return Ok(UnitText::Prose);
        };
        if !index
            .compression()
            .in_scope_ids(
                &Position::of_domain(&domain),
                index,
                self.corpus,
                Lens::Current,
            )
            .contains(id)
        {
            return Ok(UnitText::Prose);
        }
        let Some(snippet) = self.corpus.snippet(id) else {
            return Ok(UnitText::Prose);
        };
        let View::Visible { version, body } = snippet.view(Lens::Current) else {
            return Ok(UnitText::Prose);
        };
        let path = snippet.path().display().to_string();
        let source = _units::Source::snippet(
            id,
            &path,
            version.body(),
            &body,
            Lens::Current,
            self.corpus.project(),
        );
        match RepositoryUnits::of(self.view).decide(&source) {
            Decision::Prose(Fallback::Findings(findings)) => {
                Err(PublicationError::UnitFindings { findings })
            }
            Decision::Prose(Fallback::Missing | Fallback::Stale(_)) => Ok(UnitText::Prose),
            Decision::Unit(unit) => {
                let rendered = docs::render_unit_body(
                    &unit.body,
                    &RenderContext {
                        home: None,
                        values: &self.values,
                        project: self.corpus.project(),
                    },
                )
                .map_err(PublicationError::Docs)?;
                self.refusals(&unit.path, &rendered);
                let findings: Vec<_> = kept_references(&rendered.text)
                    .into_iter()
                    .map(|reference| UnitFinding {
                        path: unit.path.clone(),
                        kind: UnitFindingKind::RenderingRule {
                            rule: format!("keeps `{reference}` for an agent program to resolve"),
                        },
                    })
                    .collect();
                if !findings.is_empty() {
                    return Err(PublicationError::UnitFindings { findings });
                }
                Ok(UnitText::Held(_units::frame(id.as_str(), &rendered.text)))
            }
        }
    }

    fn domain_index(&self, domain: &DomainName) -> Result<Option<PositionIndex>, PublicationError> {
        Ok(self.indexes.get(domain).cloned())
    }
    fn missing_domain(&self, _domain: &DomainName, _file: &str) -> Option<PublicationError> {
        None
    }
}
