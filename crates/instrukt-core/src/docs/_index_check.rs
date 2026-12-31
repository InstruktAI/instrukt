//! Validation of the position indexes
//! (`project/instrukt/spec/feature/docs/position-index`, Findings and
//! Notices).
//!
//! Every `index.yaml` below the repository's `docs/` is read as YAML and
//! checked key by key, so one run reports every finding of every index
//! rather than the first parse error: the keys its position allows, the
//! shape of each value, the ids it names (delivered, of its own position,
//! `system`'s included), the agent CLIs `agents` maps, and the listed
//! ids the expanded ones already bring in. An `index.yaml` anywhere but a
//! position's root is a finding, reported from its path without reading it;
//! a domain without one is a notice. A company repository's indexes follow
//! the same rules: its own knowledge sits at the ordinary project position.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_yaml_ng::Value;

use super::_corpus::{Corpus, relative};
use super::_finding::{Finding, FindingCode, Notice, NoticeCode};
use super::_position::{AgentCli, DomainPublish, INDEX_FILE, Position, PositionIndex, SYSTEM};
use super::DocsError;
use crate::ids::{DomainName, SnippetId};
use crate::index::GlobalIndex;
use crate::publication::CompressionScope;

/// What one position's `index.yaml` may hold.
fn allowed_keys(position: &Position) -> &'static [&'static str] {
    match position {
        Position::System => &["expanded", "listed", "agents", "compression"],
        Position::Domain(_) => &[
            "description",
            "expanded",
            "listed",
            "compression",
            "skill",
            "publish",
        ],
        Position::Project => &["expanded", "listed", "compression"],
    }
}

/// The position whose root `rel` (`docs/…/index.yaml`) is the index of;
/// `None` when it sits anywhere else.
fn position_of(rel: &str) -> Option<Position> {
    let dir = rel.strip_suffix(&format!("/{INDEX_FILE}"))?;
    match dir.strip_prefix("docs/")? {
        SYSTEM => Some(Position::System),
        "project" => Some(Position::Project),
        rest => {
            let name = rest.strip_prefix("domain/")?;
            (!name.contains('/') && !super::is_reserved_domain_folder(name))
                .then(|| DomainName::parse(name).ok().map(Position::Domain))
                .flatten()
        }
    }
}

/// Whether the repository at `repo_root` holds the position `domain`
/// addresses.
pub(super) fn holds(repo_root: &Path, domain: &DomainName) -> bool {
    repo_root.join(Position::of_domain(domain).dir()).is_dir()
}

/// The `index.yaml` of the published position `domain` addresses, as
/// validation sees it: the repository's own when it holds the position,
/// the home's otherwise; `None` without one.
pub(super) fn domain_index_text(
    corpus: &Corpus,
    repo_root: &Path,
    domain: &DomainName,
) -> Result<Option<String>, DocsError> {
    let path = if holds(repo_root, domain) {
        repo_root
            .join(Position::of_domain(domain).dir())
            .join(INDEX_FILE)
    } else {
        match corpus.home() {
            Some(home) => home.domain_dir(domain).join(INDEX_FILE),
            None => return Ok(None),
        }
    };
    read_optional(&path)
}

/// The `expanded` ids of the index of `domain`, as validation sees it;
/// empty without a readable index.
pub(super) fn domain_expanded(
    corpus: &Corpus,
    repo_root: &Path,
    domain: &DomainName,
) -> Result<Vec<SnippetId>, DocsError> {
    let Some(text) = domain_index_text(corpus, repo_root, domain)? else {
        return Ok(Vec::new());
    };
    Ok(PositionIndex::parse(&Position::of_domain(domain), &text)
        .map(|index| index.expanded().to_vec())
        .unwrap_or_default())
}

fn read_optional(path: &Path) -> Result<Option<String>, DocsError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(DocsError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Every `index.yaml` below `<repo_root>/docs/`, skipping `_` directories,
/// as its repository path and its path on disk; none is read here.
fn index_files(repo_root: &Path) -> Result<Vec<(String, PathBuf)>, DocsError> {
    let docs = super::_corpus::confined_docs(repo_root)?;
    if !docs.is_dir() {
        return Ok(Vec::new());
    }
    let walker = walkdir::WalkDir::new(&docs)
        .follow_links(false)
        .follow_root_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0
                || entry.file_type().is_file()
                || !entry.file_name().to_string_lossy().starts_with('_')
        });
    let mut out = Vec::new();
    for entry in walker {
        let entry = entry.map_err(|err| DocsError::Walk {
            path: err.path().unwrap_or(&docs).to_path_buf(),
            message: crate::fsx::walk_error_message(&err),
        })?;
        if !entry.file_type().is_file() || entry.file_name() != INDEX_FILE {
            continue;
        }
        out.push((
            relative(repo_root, entry.path()),
            entry.path().to_path_buf(),
        ));
    }
    Ok(out)
}

/// Which snippets an id may name, and what each id is.
pub(super) trait Snippets {
    /// Whether `id` names a snippet, and whether that snippet is pending;
    /// `None` when it names none.
    fn pending(&self, id: &SnippetId) -> Option<bool>;
    /// The ids `id`'s closure carries beyond itself: its transitive
    /// required reads, each bare-domain read standing for that domain's
    /// `expanded` set with its closure.
    fn closure(&mut self, id: &SnippetId) -> Result<BTreeSet<SnippetId>, DocsError>;
    /// The lens through which snippet versions are read.
    fn lens(&self) -> super::Lens<'_> {
        super::Lens::Current
    }
}

/// The existing index admission rules over checkout facts already read by a
/// caller; no home or filesystem lookup is acquired by this capability.
pub(crate) fn position_index_findings(
    corpus: &Corpus,
    position: &Position,
    text: &str,
    indexes: &BTreeMap<DomainName, PositionIndex>,
) -> Result<Vec<Finding>, DocsError> {
    position_index_findings_in_lens(corpus, position, text, indexes, super::Lens::Current)
}

/// Same as [`position_index_findings`], evaluating pending and retired
/// membership through `lens`.
pub(crate) fn position_index_findings_in_lens(
    corpus: &Corpus,
    position: &Position,
    text: &str,
    indexes: &BTreeMap<DomainName, PositionIndex>,
    lens: super::Lens<'_>,
) -> Result<Vec<Finding>, DocsError> {
    let mut snippets = CheckoutSnippets {
        corpus,
        indexes,
        lens,
    };
    let mut out = Vec::new();
    Index {
        corpus,
        position,
        path: PathBuf::from(format!("{}/{INDEX_FILE}", position.dir())),
        out: &mut out,
    }
    .check(text, &mut snippets)?;
    Ok(out)
}

struct CheckoutSnippets<'a> {
    corpus: &'a Corpus,
    indexes: &'a BTreeMap<DomainName, PositionIndex>,
    lens: super::Lens<'a>,
}

impl Snippets for CheckoutSnippets<'_> {
    fn lens(&self) -> super::Lens<'_> {
        self.lens
    }

    fn pending(&self, id: &SnippetId) -> Option<bool> {
        let snippet = self.corpus.snippet(id)?;
        match snippet.view(self.lens) {
            super::View::Visible { .. } => Some(false),
            super::View::Withheld { .. } => Some(true),
            super::View::Retired => None,
        }
    }

    fn closure(&mut self, id: &SnippetId) -> Result<BTreeSet<SnippetId>, DocsError> {
        Ok(checkout_closure(
            std::slice::from_ref(id),
            self.corpus,
            self.indexes,
            self.lens,
            false,
        ))
    }
}

/// Lens-aware transitive required-read closure over a checkout corpus.
///
/// Follows `lens_required_reads` for each reached snippet; bare-domain reads
/// expand to that domain's `expanded` snippets and their closures. When
/// `include_roots` is true, each root id is included in the returned set;
/// when false, only transitive dependencies are returned.
pub(crate) fn checkout_closure(
    roots: &[SnippetId],
    corpus: &super::Corpus,
    indexes: &BTreeMap<DomainName, PositionIndex>,
    lens: super::Lens<'_>,
    include_roots: bool,
) -> BTreeSet<SnippetId> {
    let mut seen = BTreeSet::new();
    let mut domains = BTreeSet::new();
    let reads = |id: &SnippetId| {
        corpus
            .snippet(id)
            .and_then(|snippet| match snippet.view(lens) {
                super::View::Visible { version, .. } => Some(super::lens_required_reads(
                    version.body(),
                    lens,
                    corpus.project(),
                )),
                super::View::Withheld { .. } | super::View::Retired => None,
            })
            .unwrap_or_default()
    };
    let mut pending = Vec::new();
    for root in roots {
        if include_roots {
            seen.insert(root.clone());
        }
        pending.extend(reads(root));
    }
    while let Some(read) = pending.pop() {
        match read.target {
            Some(super::RefTarget::Snippet(id)) if seen.insert(id.clone()) => {
                pending.extend(reads(&id));
            }
            Some(super::RefTarget::Domain(domain)) if domains.insert(domain.clone()) => {
                if let Some(index) = indexes.get(&domain) {
                    pending.extend(index.expanded().iter().map(|id| super::Reference {
                        raw: id.as_str().to_owned(),
                        target: Some(super::RefTarget::Snippet(id.clone())),
                    }));
                }
            }
            _ => {}
        }
    }
    seen
}

/// The findings of every `index.yaml` in the repository at `repo_root`,
/// and the notices of the domains it holds without one.
pub(super) fn check(
    corpus: &Corpus,
    repo_root: &Path,
    snippets: &mut dyn Snippets,
    out: &mut Vec<Finding>,
    notices: &mut Vec<Notice>,
) -> Result<(), DocsError> {
    let mut indexed = BTreeSet::new();
    for (rel, path) in index_files(repo_root)? {
        let Some(position) = position_of(&rel) else {
            out.push(Finding::new(&rel, FindingCode::IndexNested, None));
            continue;
        };
        let text =
            std::fs::read_to_string(&path).map_err(|source| DocsError::Read { path, source })?;
        indexed.insert(position.clone());
        Index {
            corpus,
            position: &position,
            path: PathBuf::from(&rel),
            out: &mut *out,
        }
        .check(&text, snippets)?;
    }
    for domain in held_domains(repo_root)? {
        let position = Position::Domain(domain.clone());
        if !indexed.contains(&position) {
            notices.push(Notice {
                path: PathBuf::from(format!("{}/", position.dir())),
                code: NoticeCode::DomainWithoutIndex,
                value: Some(format!(
                    "`{domain}` has no {INDEX_FILE}: it is absent from the global agent files and found only through `instrukt docs index --domain {domain}`"
                )),
            });
        }
    }
    Ok(())
}

/// The domains below the repository's `docs/domain/`, by folder name.
fn held_domains(repo_root: &Path) -> Result<Vec<DomainName>, DocsError> {
    let dir = repo_root.join("docs/domain");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(DocsError::Read { path: dir, source }),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| DocsError::Read {
            path: dir.clone(),
            source,
        })?;
        let is_dir = entry
            .file_type()
            .map_err(|source| DocsError::Read {
                path: entry.path(),
                source,
            })?
            .is_dir();
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_dir
            && !name.starts_with('_')
            && !super::is_reserved_domain_folder(&name)
            && let Ok(domain) = DomainName::parse(&name)
        {
            out.push(domain);
        }
    }
    out.sort();
    Ok(out)
}

/// One position index being checked.
struct Index<'c, 'o> {
    corpus: &'c Corpus,
    position: &'c Position,
    path: PathBuf,
    out: &'o mut Vec<Finding>,
}

impl Index<'_, '_> {
    fn finding(&mut self, code: FindingCode, value: String) {
        self.out.push(Finding::new(&self.path, code, Some(value)));
    }

    fn check(&mut self, text: &str, snippets: &mut dyn Snippets) -> Result<(), DocsError> {
        let mapping = match serde_yaml_ng::from_str::<Value>(text) {
            Ok(Value::Mapping(mapping)) => mapping,
            Ok(Value::Null) => serde_yaml_ng::Mapping::new(),
            Ok(_) => {
                self.finding(
                    FindingCode::IndexInvalid,
                    "not a mapping of keys".to_owned(),
                );
                return Ok(());
            }
            Err(err) => {
                self.finding(FindingCode::IndexInvalid, err.to_string());
                return Ok(());
            }
        };
        let allowed = allowed_keys(self.position);
        let mut expanded = Vec::new();
        let mut listed = Vec::new();
        let mut described = false;
        for (key, value) in &mapping {
            let Some(name) = key.as_str().filter(|k| allowed.contains(k)) else {
                let shown = key.as_str().map_or_else(|| shown_value(key), str::to_owned);
                self.finding(FindingCode::IndexKeyNotAllowed, shown);
                continue;
            };
            match name {
                "compression" => {
                    if value.as_str().and_then(CompressionScope::parse).is_none() {
                        self.finding(
                            FindingCode::IndexShapeInvalid,
                            format!(
                                "compression: {} is not a compression scope",
                                shown_value(value)
                            ),
                        );
                    }
                }
                "description" => {
                    described = true;
                    let line = value.as_str().map(str::trim).unwrap_or_default();
                    if line.is_empty() || line.contains('\n') {
                        self.finding(
                            FindingCode::IndexShapeInvalid,
                            "description: not one non-empty line".to_owned(),
                        );
                    }
                }
                "expanded" => expanded = self.ids("expanded", value, snippets),
                "listed" => listed = self.ids("listed", value, snippets),
                "skill" => {
                    if !value.is_bool() {
                        self.finding(
                            FindingCode::IndexShapeInvalid,
                            "skill: not a boolean".to_owned(),
                        );
                    }
                }
                "publish" => {
                    if value.as_str().and_then(DomainPublish::parse).is_none() {
                        self.finding(
                            FindingCode::IndexShapeInvalid,
                            format!(
                                "publish: {} is not a publish scope (expected `all` or `host`)",
                                shown_value(value)
                            ),
                        );
                    }
                }
                _ => self.agents(value, snippets),
            }
        }
        if matches!(self.position, Position::Domain(_)) && !described {
            self.finding(
                FindingCode::IndexDescriptionMissing,
                "description".to_owned(),
            );
        }
        for id in &listed {
            if let Some(super::View::Visible { version, .. }) = self
                .corpus
                .snippet(id)
                .map(|snippet| snippet.view(snippets.lens()))
            {
                let entry = &version.frontmatter().entry;
                if entry.activation_trigger.is_some() {
                    self.finding(
                        FindingCode::IndexListedTriggered,
                        format!(
                            "listed: {id} declares activation_trigger and renders automatically under Triggered procedures; remove it from listed"
                        ),
                    );
                }
                if !entry.subscriptions.is_empty() {
                    self.finding(
                        FindingCode::IndexListedSubscribed,
                        format!(
                            "listed: {id} declares subscriptions and is runner-activated via Configured Responsibilities; remove it from listed"
                        ),
                    );
                }
            }
            for root in &expanded {
                if root == id || snippets.closure(root)?.contains(id) {
                    self.finding(
                        FindingCode::IndexListedInExpanded,
                        format!("listed: {id} is already in the closure of expanded {root}"),
                    );
                    break;
                }
            }
        }
        Ok(())
    }

    /// The well-formed ids of the list `key` holds, each checked.
    fn ids(&mut self, key: &str, value: &Value, snippets: &mut dyn Snippets) -> Vec<SnippetId> {
        let Value::Sequence(items) = value else {
            self.finding(
                FindingCode::IndexShapeInvalid,
                format!("{key}: not a list of ids"),
            );
            return Vec::new();
        };
        let mut ids = Vec::new();
        for item in items {
            let Some(id) = item.as_str().and_then(|raw| SnippetId::parse(raw).ok()) else {
                let shown = item
                    .as_str()
                    .map_or_else(|| shown_value(item), str::to_owned);
                self.finding(
                    FindingCode::IndexShapeInvalid,
                    format!("{key}: {shown} is not a snippet id"),
                );
                continue;
            };
            if !self.own(&id) {
                self.finding(
                    FindingCode::IndexIdForeign,
                    format!("{key}: {id} is not of {}", self.position),
                );
                continue;
            }
            match snippets.pending(&id) {
                None => self.finding(FindingCode::IndexIdUnresolved, format!("{key}: {id}")),
                Some(true) => self.finding(FindingCode::IndexIdPending, format!("{key}: {id}")),
                Some(false) => ids.push(id),
            }
        }
        ids
    }

    /// Whether this position's index may name `id`: every index, `system`'s
    /// included, names only its own position's snippets.
    fn own(&self, id: &SnippetId) -> bool {
        match self.position {
            Position::System => id.domain().is_some_and(|d| d.as_str() == SYSTEM),
            Position::Domain(domain) => id.domain().as_ref() == Some(domain),
            Position::Project => {
                let prefix = self.corpus.project().map(|slug| format!("project/{slug}/"));
                prefix.is_some_and(|prefix| id.as_str().starts_with(&prefix))
            }
        }
    }

    fn agents(&mut self, value: &Value, snippets: &mut dyn Snippets) {
        let Value::Mapping(map) = value else {
            self.finding(
                FindingCode::IndexShapeInvalid,
                "agents: not a map from agent runtime to ids".to_owned(),
            );
            return;
        };
        for (key, ids) in map {
            let name = key.as_str().map_or_else(|| shown_value(key), str::to_owned);
            if key.as_str().and_then(AgentCli::named).is_none() {
                self.finding(
                    FindingCode::IndexAgentInvalid,
                    format!("agents: {name} (provider names require 1–64 ASCII characters: a leading letter, then letters, digits, underscores or hyphens)"),
                );
                continue;
            }
            self.ids(&format!("agents.{name}"), ids, snippets);
        }
    }
}

/// Which snippets exist and are pending, by what the repository holds and,
/// for the positions it does not hold, by the home's global index.
pub(super) fn pending_in(
    corpus: &Corpus,
    repo_root: &Path,
    index: Option<&GlobalIndex>,
    id: &SnippetId,
) -> Option<bool> {
    let own = match id.domain() {
        Some(domain) => holds(repo_root, &domain) || corpus.published_domains().contains(&domain),
        None => true,
    };
    if own {
        return corpus.snippet(id).map(super::Snippet::is_pending);
    }
    index?
        .snippets
        .iter()
        .find(|entry| &entry.id == id)
        .map(|entry| !entry.delivered_by.is_empty())
}

/// A YAML value that is no string, as the operator wrote it.
pub(super) fn shown_value(value: &serde_yaml_ng::Value) -> String {
    serde_yaml_ng::to_string(value)
        .map(|text| text.trim().to_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::{Lens, SourceFile};
    use crate::ids::TodoSlug;

    fn procedure_source(path: &str, frontmatter: &str) -> SourceFile {
        SourceFile {
            path: path.to_owned(),
            text: format!(
                "---\ndescription: A procedure.\n{frontmatter}---\n\n# Sample — Procedure\n\n## Goal\n\nDo work.\n"
            ),
        }
    }

    fn domain_findings(
        sources: Vec<SourceFile>,
        index_yaml: &str,
        lens: Lens<'_>,
    ) -> Vec<FindingCode> {
        let corpus = Corpus::from_sources(None, None, sources);
        let position = Position::Domain(DomainName::parse("acme").unwrap());
        let indexes = BTreeMap::new();
        position_index_findings_in_lens(&corpus, &position, index_yaml, &indexes, lens)
            .unwrap()
            .into_iter()
            .map(|finding| finding.code)
            .collect()
    }

    #[test]
    fn an_index_belongs_to_the_position_at_whose_root_it_sits() {
        assert_eq!(
            position_of("docs/system/index.yaml"),
            Some(Position::System)
        );
        assert_eq!(
            position_of("docs/domain/general/index.yaml"),
            Some(Position::Domain(DomainName::parse("general").unwrap()))
        );
        assert_eq!(
            position_of("docs/project/index.yaml"),
            Some(Position::Project)
        );
        assert_eq!(
            position_of("docs/domain/sdlc/index.yaml"),
            Some(Position::Domain(DomainName::parse("sdlc").unwrap()))
        );
        for rel in [
            "docs/index.yaml",
            "docs/general/index.yaml",
            "docs/system/policy/index.yaml",
            "docs/domain/system/index.yaml",
            "docs/domain/sdlc/spec/index.yaml",
            "docs/third-party/index.yaml",
        ] {
            assert_eq!(position_of(rel), None, "{rel}");
        }
    }

    #[test]
    fn each_position_allows_its_own_keys() {
        assert!(allowed_keys(&Position::System).contains(&"agents"));
        assert!(!allowed_keys(&Position::Project).contains(&"agents"));
        assert!(
            allowed_keys(&Position::Domain(DomainName::parse("x").unwrap()))
                .contains(&"description")
        );
        assert!(!allowed_keys(&Position::System).contains(&"description"));
    }

    #[test]
    fn listed_rejects_a_procedure_declaring_activation_trigger() {
        let findings = domain_findings(
            vec![procedure_source(
                "docs/domain/acme/procedure/run.md",
                "activation_trigger: When work starts.\n",
            )],
            "description: Acme.\nlisted: [acme/procedure/run]\n",
            Lens::Current,
        );
        assert_eq!(findings, [FindingCode::IndexListedTriggered]);
    }

    #[test]
    fn listed_rejects_a_procedure_declaring_subscriptions() {
        let findings = domain_findings(
            vec![procedure_source(
                "docs/domain/acme/procedure/run.md",
                "role: runner\nsubscription_home: project\nsubscriptions: ['acme.events.*']\n",
            )],
            "description: Acme.\nlisted: [acme/procedure/run]\n",
            Lens::Current,
        );
        assert_eq!(findings, [FindingCode::IndexListedSubscribed]);
    }

    #[test]
    fn listed_reports_both_findings_when_a_procedure_declares_trigger_and_subscriptions() {
        let findings = domain_findings(
            vec![procedure_source(
                "docs/domain/acme/procedure/run.md",
                "role: runner\nactivation_trigger: When work starts.\nsubscriptions: ['acme.events.*']\n",
            )],
            "description: Acme.\nlisted: [acme/procedure/run]\n",
            Lens::Current,
        );
        assert_eq!(
            findings,
            [
                FindingCode::IndexListedTriggered,
                FindingCode::IndexListedSubscribed,
            ]
        );
    }

    #[test]
    fn listed_allows_a_role_only_procedure() {
        let findings = domain_findings(
            vec![procedure_source(
                "docs/domain/acme/procedure/worker.md",
                "role: worker\n",
            )],
            "description: Acme.\nlisted: [acme/procedure/worker]\n",
            Lens::Current,
        );
        assert_eq!(findings, []);
    }

    #[test]
    fn expanded_allows_a_triggered_procedure() {
        let findings = domain_findings(
            vec![procedure_source(
                "docs/domain/acme/procedure/run.md",
                "activation_trigger: When work starts.\n",
            )],
            "description: Acme.\nexpanded: [acme/procedure/run]\n",
            Lens::Current,
        );
        assert_eq!(findings, []);
    }

    #[test]
    fn target_lens_companion_adding_activation_trigger_is_rejected_in_listed() {
        let slug = TodoSlug::parse("add-trigger").unwrap();
        let sources = vec![
            procedure_source("docs/domain/acme/procedure/run.md", "role: worker\n"),
            procedure_source(
                "docs/domain/acme/procedure/run.add-trigger.md",
                "role: worker\nactivation_trigger: When work starts.\n",
            ),
        ];
        let index = "description: Acme.\nlisted: [acme/procedure/run]\n";

        assert_eq!(domain_findings(sources.clone(), index, Lens::Current), []);
        assert_eq!(
            domain_findings(sources, index, Lens::Target(&slug)),
            [FindingCode::IndexListedTriggered]
        );
    }
}
