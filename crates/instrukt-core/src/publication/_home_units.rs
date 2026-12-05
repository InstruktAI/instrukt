//! Confined published-position membership and unit resolution for one reader.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::_units::{self, Decision, Fallback, UnitFinding};
use super::{CompressionScope, PublicationError};
use crate::docs::{self, Corpus, INDEX_FILE, Lens, Position, PositionIndex, SourceFile, View};
use crate::home::Home;
use crate::ids::{DomainName, SnippetId};
use crate::index::{GlobalIndex, IndexScope};

pub(crate) fn position_index(
    home: &Home,
    domain: &DomainName,
) -> Result<Option<PositionIndex>, PublicationError> {
    let path = super::_tx::confined(
        &home.docs_dir(),
        &Path::new(domain.as_str()).join(INDEX_FILE),
    )?;
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(PublicationError::Io { path, source }),
    };
    PositionIndex::parse(&Position::of_domain(domain), &text)
        .map(Some)
        .map_err(|source| PublicationError::Parse { path, source })
}

struct PublishedPosition {
    index: Option<PositionIndex>,
    corpus: Corpus,
    selected: BTreeSet<SnippetId>,
}

pub(crate) enum DomainUnit {
    Held(String),
    Prose,
    Fallback(Vec<UnitFinding>),
}

/// What home-unit resolution decides for one snippet: either outside
/// compression scope (render prose cleanly) or an in-scope unit decision.
pub(super) enum HomeUnitDecision {
    OutOfScope,
    Decision(Decision),
}

pub(crate) struct HomeUnitResolver<'a> {
    home: &'a Home,
    lineage: &'a GlobalIndex,
    positions: RefCell<BTreeMap<DomainName, PublishedPosition>>,
}

impl<'a> HomeUnitResolver<'a> {
    pub(crate) fn new(home: &'a Home, lineage: &'a GlobalIndex) -> Self {
        Self {
            home,
            lineage,
            positions: RefCell::new(BTreeMap::new()),
        }
    }

    fn ensure(&self, domain: &DomainName) -> Result<(), PublicationError> {
        if self.positions.borrow().contains_key(domain) {
            return Ok(());
        }
        let index = position_index(self.home, domain)?;
        let mut sources = Vec::new();
        if index
            .as_ref()
            .is_some_and(|index| index.compression() != CompressionScope::Off)
        {
            for entry in self.lineage.snippets.iter().filter(|entry| {
                entry.scope == IndexScope::Global && entry.domain == domain.as_str()
            }) {
                let path = super::_tx::confined(&self.home.docs_dir(), &entry.path)?;
                let text = match std::fs::read_to_string(&path) {
                    Ok(text) => text,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(source) => return Err(PublicationError::Io { path, source }),
                };
                if let Some(origin) = docs::published_source(&entry.id) {
                    sources.push(SourceFile { path: origin, text });
                }
            }
        }
        let corpus = Corpus::from_sources(None, Some(self.home), sources);
        let selected = index
            .as_ref()
            .map(|index| {
                index
                    .compression()
                    .in_scope_ids(&Position::of_domain(domain), index, &corpus, Lens::Current)
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default();
        self.positions.borrow_mut().insert(
            domain.clone(),
            PublishedPosition {
                index,
                corpus,
                selected,
            },
        );
        Ok(())
    }

    pub(crate) fn index(
        &self,
        domain: &DomainName,
    ) -> Result<Option<PositionIndex>, PublicationError> {
        self.ensure(domain)?;
        Ok(self
            .positions
            .borrow()
            .get(domain)
            .and_then(|position| position.index.clone()))
    }

    pub(super) fn decision(&self, id: &SnippetId) -> Result<HomeUnitDecision, PublicationError> {
        let Some(domain) = id.domain() else {
            return Ok(HomeUnitDecision::OutOfScope);
        };
        self.ensure(&domain)?;
        let positions = self.positions.borrow();
        let Some(position) = positions.get(&domain).filter(|position| {
            position
                .index
                .as_ref()
                .is_some_and(|index| index.compression() != CompressionScope::Off)
                && position.selected.contains(id)
        }) else {
            return Ok(HomeUnitDecision::OutOfScope);
        };
        let Some(digest) = self
            .lineage
            .snippets
            .iter()
            .find(|entry| &entry.id == id)
            .and_then(|entry| entry.content_sha256.as_deref())
        else {
            return Ok(HomeUnitDecision::OutOfScope);
        };
        let Some(snippet) = position.corpus.snippet(id) else {
            return Ok(HomeUnitDecision::OutOfScope);
        };
        let View::Visible { version, body } = snippet.view(Lens::Current) else {
            return Ok(HomeUnitDecision::OutOfScope);
        };
        let path = self
            .home
            .docs_dir()
            .join(format!("{id}.md"))
            .display()
            .to_string();
        let source = _units::Source::recorded(id, &path, version.body(), &body, None, digest);
        let Some((_, rel)) = id.as_str().split_once('/') else {
            return Ok(HomeUnitDecision::OutOfScope);
        };
        Ok(HomeUnitDecision::Decision(_units::decide(
            _units::read_home(self.home, &domain, &format!("{rel}.md")),
            &source,
        )))
    }
    pub(crate) fn read(
        &self,
        rendered: &DomainName,
        id: &SnippetId,
    ) -> Result<DomainUnit, PublicationError> {
        if self
            .index(rendered)?
            .is_some_and(|index| index.compression() == CompressionScope::Off)
        {
            return Ok(DomainUnit::Prose);
        }
        Ok(match self.decision(id)? {
            HomeUnitDecision::OutOfScope => DomainUnit::Prose,
            HomeUnitDecision::Decision(Decision::Unit(unit)) => {
                DomainUnit::Held(_units::frame(id.as_str(), &unit.body))
            }
            HomeUnitDecision::Decision(Decision::Prose(Fallback::Findings(findings))) => {
                DomainUnit::Fallback(findings)
            }
            HomeUnitDecision::Decision(Decision::Prose(Fallback::Missing | Fallback::Stale(_))) => {
                DomainUnit::Prose
            }
        })
    }
}
