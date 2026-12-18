//! Checkout-only budget inspection through publication's global renderer.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::_agents::DESTINATIONS;
use super::_patch::Contribution;
use super::_render::{Rendering, Source, UnitText, global_file_text, kept_references};
use super::_source::{Committed, EntryIndex};
use super::_units::{self, Decision, Fallback, RepositoryUnits, UnitFinding, UnitFindingKind};
use super::{CompressionScope, PublicationError, RepositoryView};
use crate::config::{CONFIG_FILE_NAME, OfflineDefaults, RootDocument, classify_root};
use crate::docs::{
    self, Corpus, INDEX_FILE, Lens, Position, PositionIndex, RenderContext, Rendered, Taxonomy,
    Values, View,
};
use crate::ids::{DomainName, ProjectSlug, SnippetId, TodoSlug};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadingPathKind {
    Domain,
    Procedure,
}

impl ReadingPathKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Domain => "domain",
            Self::Procedure => "procedure",
        }
    }
}

/// Diagnostic full-closure reading-path measurement for a published domain or
/// role-declaring procedure. Purely informational; never gates `passed()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadingPathBudget {
    pub kind: ReadingPathKind,
    pub id: String,
    pub role: Option<String>,
    pub bytes: usize,
    pub words: usize,
    pub compressed_bytes: usize,
    pub prose_bytes: usize,
    pub compressed_snippets: usize,
    pub prose_snippets: usize,
}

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
    pub reading_paths: Vec<ReadingPathBudget>,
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

pub fn check_budget(
    root: &Path,
    target: Option<&TodoSlug>,
) -> Result<BudgetReport, PublicationError> {
    check_budget_in_view(RepositoryView::WorkingTree(root), target)
}

pub fn check_budget_in_view(
    view: RepositoryView<'_>,
    target: Option<&TodoSlug>,
) -> Result<BudgetReport, PublicationError> {
    let loaded = match view {
        RepositoryView::WorkingTree(root) => Committed::working_tree_confined_docs(root),
        RepositoryView::Index { root, index } => {
            Committed::read_index(root, index).map(|committed| (committed, Vec::new()))
        }
    };
    let (view, read_issues) = match loaded {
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
    let lens = target.map_or(Lens::Current, Lens::Target);
    let mut found = BTreeSet::new();
    for path in view
        .links()
        .filter(|path| matches!(*path, "docs" | "docs/system"))
    {
        found.insert(checkout_finding(path, BudgetFindingKind::Link));
    }
    if view.below("docs/system/").next().is_none() && found.is_empty() && read_issues.is_empty() {
        return Ok(BudgetReport::default());
    }
    let project = match classify_root(view.file(CONFIG_FILE_NAME)) {
        RootDocument::ProjectLayer { slug, .. } => slug,
        _ => None,
    };
    let corpus = Corpus::from_sources(project.clone(), None, view.doc_sources());
    let (mut held, _) = super::_tree::held_positions(&view);
    let system = DomainName::parse(docs::SYSTEM).map_err(|error| PublicationError::Rendering {
        file: "docs/system/index.yaml".to_owned(),
        reason: error.to_string(),
    })?;
    if !held.contains(&system) {
        held.push(system.clone());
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
            EntryIndex::Absent if domain == &system => {
                found.insert(checkout_finding(
                    &file,
                    BudgetFindingKind::Input("the System position has no index".to_owned()),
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
        for finding in
            docs::position_index_findings_in_lens(&corpus, &position, text, &indexes, lens)?
        {
            found.insert(checkout_finding(
                &finding.path.display().to_string(),
                BudgetFindingKind::Structural(finding.to_string()),
            ));
        }
    }
    let units = indexes
        .get(&system)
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
            || link == "docs/system"
            || link.starts_with("docs/system/")
            || link == "docs/domain"
            || link.starts_with("docs/domain/");
        let compressed = units
            && (link == _units::PLACE
                || link.starts_with("docs/_compressed/system/")
                || link == "docs/_compressed/system"
                || link.starts_with("docs/_compressed/domain/")
                || link == "docs/_compressed/domain");
        if input || compressed {
            found.insert(checkout_finding(link, BudgetFindingKind::Link));
        }
    }
    for finding in _units::reserved_folders(&view)
        .into_iter()
        .filter(|finding| {
            finding.path.starts_with("docs/system/") || finding.path.starts_with("docs/domain/")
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
    let snippets = Contribution::of(&owner, &corpus, &held)
        .snippets
        .into_iter()
        .filter_map(|mut entry| {
            let snippet = corpus.snippet(&entry.id)?;
            match snippet.view(lens) {
                View::Retired => None,
                View::Withheld { .. } => Some(entry),
                View::Visible { version, .. } => {
                    let frontmatter = version.frontmatter();
                    entry.delivered_by.clear();
                    entry.description = frontmatter.description.clone().unwrap_or_default();
                    entry.activation_trigger = frontmatter.entry.activation_trigger.clone();
                    Some(entry)
                }
            }
        })
        .collect();
    let index = crate::index::GlobalIndex {
        snippets,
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
            lens,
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
                        "docs/system/index.yaml",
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
    if report.findings.is_empty() {
        report.reading_paths = measure_reading_paths(
            &view,
            &corpus,
            &indexes,
            &system,
            &Values::offline(&defaults),
            lens,
        );
    }
    Ok(report)
}

fn measure_reading_paths(
    view: &Committed,
    corpus: &Corpus,
    indexes: &BTreeMap<DomainName, PositionIndex>,
    system: &DomainName,
    values: &Values<'_>,
    lens: Lens<'_>,
) -> Vec<ReadingPathBudget> {
    let mut scope_cache: BTreeMap<DomainName, BTreeSet<SnippetId>> = BTreeMap::new();
    for (domain, index) in indexes {
        let ids = if index.compression() == CompressionScope::Off {
            BTreeSet::new()
        } else {
            index
                .compression()
                .in_scope_ids(&Position::of_domain(domain), index, corpus, lens)
                .into_iter()
                .collect()
        };
        scope_cache.insert(domain.clone(), ids);
    }

    // Ambient `docs/system/` baseline snippets loaded at startup are omitted
    // from non-system closures, matching `instrukt docs get <id> --closure`.
    let ambient_system: BTreeSet<SnippetId> = indexes
        .get(system)
        .map(|sys_index| {
            docs::checkout_closure(sys_index.expanded(), corpus, indexes, lens, true)
                .into_iter()
                .filter(|id| id.domain().as_ref() == Some(system))
                .collect()
        })
        .unwrap_or_default();

    let units_repo = RepositoryUnits::of(view);
    let cx = RenderContext {
        home: None,
        values,
        project: corpus.project(),
    };
    let mut snippet_cache: BTreeMap<SnippetId, (usize, usize, bool)> = BTreeMap::new();
    let mut measure_snippet = |id: &SnippetId| -> Option<(usize, usize, bool)> {
        if let Some(&cached) = snippet_cache.get(id) {
            return Some(cached);
        }
        let snippet = corpus.snippet(id)?;
        let View::Visible { version, body } = snippet.view(lens) else {
            return None;
        };
        let in_scope = id
            .domain()
            .and_then(|domain| scope_cache.get(&domain))
            .is_some_and(|ids| ids.contains(id));
        let (text, compressed) = if in_scope {
            let path = snippet.path().display().to_string();
            let source =
                _units::Source::snippet(id, &path, version.body(), &body, lens, corpus.project());
            match units_repo.decide(&source) {
                Decision::Unit(unit) => {
                    let rendered = docs::render_unit_body(&unit.body, &cx)
                        .map(|r| r.text)
                        .unwrap_or_else(|_| unit.body.clone());
                    (_units::frame(id.as_str(), &rendered), true)
                }
                Decision::Prose(_) => {
                    let rendered = version
                        .render(lens, &cx)
                        .map(|r| r.text)
                        .unwrap_or_else(|_| body.to_owned());
                    (rendered, false)
                }
            }
        } else {
            let rendered = version
                .render(lens, &cx)
                .map(|r| r.text)
                .unwrap_or_else(|_| body.to_owned());
            (rendered, false)
        };
        let stats = (text.len(), text.split_whitespace().count(), compressed);
        snippet_cache.insert(id.clone(), stats);
        Some(stats)
    };

    let mut out = Vec::new();

    // 1. Published non-system domains (sorted by domain name).
    for (domain, index) in indexes {
        if domain == system {
            continue;
        }
        let closure_ids = docs::checkout_closure(index.expanded(), corpus, indexes, lens, true);
        let mut stats = ReadingPathBudget {
            kind: ReadingPathKind::Domain,
            id: domain.as_str().to_owned(),
            role: None,
            bytes: 0,
            words: 0,
            compressed_bytes: 0,
            prose_bytes: 0,
            compressed_snippets: 0,
            prose_snippets: 0,
        };
        for id in closure_ids {
            if ambient_system.contains(&id) {
                continue;
            }
            if let Some((bytes, words, compressed)) = measure_snippet(&id) {
                stats.bytes += bytes;
                stats.words += words;
                if compressed {
                    stats.compressed_bytes += bytes;
                    stats.compressed_snippets += 1;
                } else {
                    stats.prose_bytes += bytes;
                    stats.prose_snippets += 1;
                }
            }
        }
        out.push(stats);
    }

    // 2. Role-declaring procedures (sorted by snippet id).
    let mut role_procedures: Vec<(SnippetId, String)> = corpus
        .snippets()
        .iter()
        .filter(|snippet| snippet.taxonomy() == Taxonomy::Procedure)
        .filter_map(|snippet| {
            let View::Visible { version, .. } = snippet.view(lens) else {
                return None;
            };
            let role = version.frontmatter().entry.role.clone()?;
            Some((snippet.id().clone(), role))
        })
        .collect();
    role_procedures.sort_by(|a, b| a.0.cmp(&b.0));

    for (proc_id, role) in role_procedures {
        let closure_ids =
            docs::checkout_closure(std::slice::from_ref(&proc_id), corpus, indexes, lens, true);
        let omit_system = proc_id.domain().as_ref() != Some(system);
        let mut stats = ReadingPathBudget {
            kind: ReadingPathKind::Procedure,
            id: proc_id.as_str().to_owned(),
            role: Some(role),
            bytes: 0,
            words: 0,
            compressed_bytes: 0,
            prose_bytes: 0,
            compressed_snippets: 0,
            prose_snippets: 0,
        };
        for id in closure_ids {
            if omit_system && ambient_system.contains(&id) {
                continue;
            }
            if let Some((bytes, words, compressed)) = measure_snippet(&id) {
                stats.bytes += bytes;
                stats.words += words;
                if compressed {
                    stats.compressed_bytes += bytes;
                    stats.compressed_snippets += 1;
                } else {
                    stats.prose_bytes += bytes;
                    stats.prose_snippets += 1;
                }
            }
        }
        out.push(stats);
    }

    out
}

struct CheckoutGlobal<'a> {
    view: &'a Committed,
    corpus: &'a Corpus,
    indexes: &'a BTreeMap<DomainName, PositionIndex>,
    values: Values<'a>,
    lens: Lens<'a>,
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
                "docs/system/index.yaml",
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
        let View::Visible { version, .. } = snippet.view(self.lens) else {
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
            .render(self.lens, &cx)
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
            .in_scope_ids(&Position::of_domain(&domain), index, self.corpus, self.lens)
            .contains(id)
        {
            return Ok(UnitText::Prose);
        }
        let Some(snippet) = self.corpus.snippet(id) else {
            return Ok(UnitText::Prose);
        };
        let View::Visible { version, body } = snippet.view(self.lens) else {
            return Ok(UnitText::Prose);
        };
        let path = snippet.path().display().to_string();
        let source = _units::Source::snippet(
            id,
            &path,
            version.body(),
            &body,
            self.lens,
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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::git;
    use crate::publication::inspect_units_in_view;

    fn write_file(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn init_repo(root: &Path) {
        git::run(root, ["init", "-q"]).unwrap();
        git::run(root, ["config", "user.name", "Test"]).unwrap();
        git::run(root, ["config", "user.email", "test@example.com"]).unwrap();
    }

    fn unit_for(snippet: &str, body: &str) -> String {
        let prose = docs::split_frontmatter(snippet).1;
        let digest = _units::source_digest(prose);
        format!("---\nsource_sha256: {digest}\nmodel: test-model\n---\n{body}")
    }

    #[test]
    fn index_view_reads_staged_contents_independently_of_working_tree() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_repo(root);

        let alpha =
            "---\ndescription: Alpha.\n---\n# Alpha — Policy\n\n## Rules\n\n- Stay within cap.\n";
        write_file(
            root,
            CONFIG_FILE_NAME,
            &format!(
                "schema_version: {}\nproject: demo\n",
                crate::config::PROJECT_SCHEMA_VERSION
            ),
        );
        write_file(
            root,
            "docs/system/index.yaml",
            "expanded:\n  - system/policy/alpha\n",
        );
        write_file(root, "docs/system/policy/alpha.md", alpha);
        write_file(
            root,
            "docs/_compressed/system/policy/alpha.md",
            &unit_for(alpha, "- MUST stay within cap.\n"),
        );
        git::run(root, ["add", "."]).unwrap();

        // Corrupt working tree with an unstaged edit and huge bloat; staged index stays clean.
        let huge = format!(
            "---\ndescription: Alpha.\n---\n# Alpha\n\n{}\n",
            "x".repeat(30_000)
        );
        write_file(root, "docs/system/policy/alpha.md", &huge);

        let working_units = inspect_units_in_view(RepositoryView::WorkingTree(root), None).unwrap();
        assert_eq!(working_units.stale.len(), 1);

        let staged_units =
            inspect_units_in_view(RepositoryView::Index { root, index: None }, None).unwrap();
        assert_eq!(
            staged_units.outcome(),
            _units::UnitsOutcome::NothingToCompress
        );

        let working_budget = check_budget_in_view(RepositoryView::WorkingTree(root), None).unwrap();
        assert!(!working_budget.passed());

        let staged_budget =
            check_budget_in_view(RepositoryView::Index { root, index: None }, None).unwrap();
        assert!(staged_budget.passed(), "{staged_budget:?}");
    }

    #[test]
    fn target_lens_includes_planned_listed_and_triggered_entries_and_excludes_retired() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_repo(root);

        let todo = TodoSlug::parse("my-todo").unwrap();
        let alpha = "---\ndescription: Alpha.\n---\n# Alpha — Policy\n\n## Rules\n\n- Base.\n";
        write_file(
            root,
            CONFIG_FILE_NAME,
            &format!(
                "schema_version: {}\nproject: demo\n",
                crate::config::PROJECT_SCHEMA_VERSION
            ),
        );
        write_file(
            root,
            "docs/system/index.yaml",
            "expanded:\n  - system/policy/alpha\nlisted:\n  - system/policy/planned-listed\n",
        );
        write_file(root, "docs/system/policy/alpha.md", alpha);
        write_file(
            root,
            "docs/_compressed/system/policy/alpha.md",
            &unit_for(alpha, "- Base.\n"),
        );
        let long_desc = "L".repeat(200);
        write_file(
            root,
            "docs/system/policy/planned-listed.md",
            &format!("---\ndescription: {long_desc}\ndelivered_by:\n  - my-todo\n---\n# Planned\n"),
        );
        let trig_desc = "T".repeat(180);
        write_file(
            root,
            "docs/system/procedure/planned-trig.md",
            &format!(
                "---\ndescription: {trig_desc}\nactivation_trigger: When testing target budget.\ndelivered_by:\n  - my-todo\n---\n# Triggered\n"
            ),
        );
        let retired_desc = "R".repeat(120);
        write_file(
            root,
            "docs/system/procedure/retired-trig.md",
            &format!(
                "---\ndescription: {retired_desc}\nactivation_trigger: Old trigger.\n---\n# Old\n"
            ),
        );
        write_file(root, "docs/system/procedure/retired-trig.my-todo.md", "");

        let target_report =
            check_budget_in_view(RepositoryView::WorkingTree(root), Some(&todo)).unwrap();
        assert!(target_report.passed(), "{target_report:?}");
        assert!(!target_report.entrypoints.is_empty());

        // Removing `planned-trig` reduces measured bytes, proving target-delivered procedures are counted.
        let bytes_with_planned = target_report.entrypoints[0].bytes;
        fs::remove_file(root.join("docs/system/procedure/planned-trig.md")).unwrap();
        let target_without_trig =
            check_budget_in_view(RepositoryView::WorkingTree(root), Some(&todo)).unwrap();
        assert!(target_without_trig.passed(), "{target_without_trig:?}");
        assert!(
            bytes_with_planned > target_without_trig.entrypoints[0].bytes,
            "expected planned triggered procedure to contribute bytes under Lens::Target"
        );

        // Removing the retiring companion makes `retired-trig` live again, increasing measured bytes.
        let bytes_retired = target_without_trig.entrypoints[0].bytes;
        fs::remove_file(root.join("docs/system/procedure/retired-trig.my-todo.md")).unwrap();
        let target_unretired =
            check_budget_in_view(RepositoryView::WorkingTree(root), Some(&todo)).unwrap();
        assert!(target_unretired.passed(), "{target_unretired:?}");
        assert!(
            target_unretired.entrypoints[0].bytes > bytes_retired,
            "expected retiring companion to reduce measured bytes under Lens::Target"
        );
    }

    #[test]
    fn reading_paths_measure_domains_and_role_procedures_diagnostically_without_caps() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_repo(root);

        let sys_rule = "---\ndescription: Sys.\n---\n# Sys — Policy\n\n## Rules\n\n- Always on.\n";
        let dom_rule = "---\ndescription: Dom.\n---\n# Dom — Policy\n\n## Rules\n\n- Follow domain policy with many descriptive words.\n";
        let proc_doc = format!(
            "---\ndescription: Run role.\nrole: worker\n---\n# Worker — Procedure\n\n## Required reads\n\n- system/policy/sys\n- acme\n\n## Steps\n\n{}\n",
            "word ".repeat(6000)
        );
        write_file(
            root,
            CONFIG_FILE_NAME,
            &format!(
                "schema_version: {}\nproject: demo\n",
                crate::config::PROJECT_SCHEMA_VERSION
            ),
        );
        write_file(
            root,
            "docs/system/index.yaml",
            "expanded:\n  - system/policy/sys\n",
        );
        write_file(root, "docs/system/policy/sys.md", sys_rule);
        write_file(
            root,
            "docs/_compressed/system/policy/sys.md",
            &unit_for(sys_rule, "- Always on.\n"),
        );
        write_file(
            root,
            "docs/domain/acme/index.yaml",
            "description: Acme domain.\nexpanded:\n  - acme/policy/dom\n",
        );
        write_file(root, "docs/domain/acme/policy/dom.md", dom_rule);
        write_file(
            root,
            "docs/_compressed/domain/acme/policy/dom.md",
            &unit_for(dom_rule, "- Follow domain.\n"),
        );
        write_file(root, "docs/domain/acme/procedure/work.md", &proc_doc);

        let report = check_budget_in_view(RepositoryView::WorkingTree(root), None).unwrap();
        // Large procedure reading path is purely diagnostic and never fails budget.
        assert!(report.passed(), "{report:?}");
        assert_eq!(report.reading_paths.len(), 2);

        let domain_path = &report.reading_paths[0];
        assert_eq!(domain_path.kind, ReadingPathKind::Domain);
        assert_eq!(domain_path.id, "acme");
        assert_eq!(domain_path.role, None);
        assert_eq!(domain_path.compressed_snippets, 1);
        assert_eq!(domain_path.prose_snippets, 0);
        assert_eq!(domain_path.bytes, domain_path.compressed_bytes);
        assert_eq!(domain_path.prose_bytes, 0);
        assert!(domain_path.words > 0);

        let proc_path = &report.reading_paths[1];
        assert_eq!(proc_path.kind, ReadingPathKind::Procedure);
        assert_eq!(proc_path.id, "acme/procedure/work");
        assert_eq!(proc_path.role.as_deref(), Some("worker"));
        // Includes compressed `acme/policy/dom` + prose `acme/procedure/work`, omitting ambient `system/policy/sys`.
        assert_eq!(proc_path.compressed_snippets, 1);
        assert_eq!(proc_path.prose_snippets, 1);
        assert_eq!(
            proc_path.bytes,
            proc_path.compressed_bytes + proc_path.prose_bytes
        );
        assert!(proc_path.words >= 6000);

        // Lens-aware closure: a pending required read inside a planned block is included under
        // Lens::Target(&slug) and omitted under Lens::Current.
        let todo = TodoSlug::parse("add-extra").unwrap();
        let extra = "---\ndescription: Extra.\ndelivered_by:\n  - add-extra\n---\n# Extra — Policy\n\n## Rules\n\n- Extra pending rule.\n";
        let proc_with_pending = "---\ndescription: Run role.\nrole: worker\n---\n# Worker — Procedure\n\n## Required reads\n\n- system/policy/sys\n- acme\n<!-- planned:add-extra -->\n- acme/policy/extra\n<!-- /planned -->\n\n## Steps\n\n- Do work.\n";
        write_file(root, "docs/domain/acme/policy/extra.md", extra);
        write_file(
            root,
            "docs/domain/acme/procedure/work.md",
            proc_with_pending,
        );

        let current_report = check_budget_in_view(RepositoryView::WorkingTree(root), None).unwrap();
        assert!(current_report.passed(), "{current_report:?}");
        let current_proc = current_report
            .reading_paths
            .iter()
            .find(|p| p.id == "acme/procedure/work")
            .unwrap();
        assert_eq!(current_proc.prose_snippets, 1);

        let target_report =
            check_budget_in_view(RepositoryView::WorkingTree(root), Some(&todo)).unwrap();
        assert!(target_report.passed(), "{target_report:?}");
        let target_proc = target_report
            .reading_paths
            .iter()
            .find(|p| p.id == "acme/procedure/work")
            .unwrap();
        assert_eq!(
            target_proc.prose_snippets, 2,
            "target lens must include pending required read from planned block"
        );
        assert!(target_proc.bytes > current_proc.bytes);
    }
}
