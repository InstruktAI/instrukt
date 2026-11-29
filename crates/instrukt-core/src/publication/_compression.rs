//! Position-local compression membership, independent of a repository's
//! configuration or publication state.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::docs::{self, Corpus, Lens, Position, PositionIndex, RefTarget, View};
use crate::ids::SnippetId;

/// How much of one documentation position is eligible for compressed units.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum CompressionScope {
    Off,
    #[default]
    Baseline,
    Listed,
    Everything,
}

impl CompressionScope {
    /// The exact vocabulary accepted by position indexes.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "baseline" => Some(Self::Baseline),
            "listed" => Some(Self::Listed),
            "everything" => Some(Self::Everything),
            _ => None,
        }
    }

    /// Visible members of `position` in traversal order. Required reads never
    /// cross the position boundary, even when their source is co-located.
    pub fn in_scope_ids(
        self,
        position: &Position,
        index: &PositionIndex,
        corpus: &Corpus,
        lens: Lens<'_>,
    ) -> Vec<SnippetId> {
        let mut walk = Membership {
            position,
            index,
            corpus,
            lens,
            seen: BTreeSet::new(),
            ids: Vec::new(),
        };
        if self == Self::Off {
            return walk.ids;
        }
        if self == Self::Everything {
            for snippet in corpus.snippets() {
                walk.add(snippet.id());
            }
            return walk.ids;
        }
        for id in index.expanded() {
            walk.follow(id);
        }
        if let PositionIndex::General(general) = index {
            for ids in general.agents.values() {
                for id in ids {
                    walk.follow(id);
                }
            }
        }
        if self == Self::Listed {
            for id in index.listed() {
                walk.add(id);
            }
        }
        walk.ids
    }
}

struct Membership<'a> {
    position: &'a Position,
    index: &'a PositionIndex,
    corpus: &'a Corpus,
    lens: Lens<'a>,
    seen: BTreeSet<SnippetId>,
    ids: Vec<SnippetId>,
}

impl Membership<'_> {
    fn visible(&self, id: &SnippetId) -> Option<&docs::Snippet> {
        self.corpus.snippet(id).filter(|snippet| {
            snippet.path().starts_with(self.position.dir())
                && matches!(snippet.view(self.lens), View::Visible { .. })
        })
    }

    fn add(&mut self, id: &SnippetId) {
        if self.visible(id).is_some() && self.seen.insert(id.clone()) {
            self.ids.push(id.clone());
        }
    }

    fn follow(&mut self, id: &SnippetId) {
        if self.seen.contains(id) {
            return;
        }
        let Some(snippet) = self.visible(id) else {
            return;
        };
        let View::Visible { version, .. } = snippet.view(self.lens) else {
            return;
        };
        let reads = docs::lens_required_reads(version.body(), self.lens, self.corpus.project());
        self.seen.insert(id.clone());
        for read in reads {
            match read.target {
                Some(RefTarget::Snippet(nested)) => self.follow(&nested),
                Some(RefTarget::Domain(domain))
                    if self.position.domain().as_ref() == Some(&domain) =>
                {
                    for nested in self.index.expanded() {
                        self.follow(nested);
                    }
                }
                _ => {}
            }
        }
        self.ids.push(id.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::CompressionScope;
    use crate::docs::{Corpus, Lens, Position, PositionIndex, SourceFile};
    use crate::ids::{DomainName, SnippetId};

    #[test]
    fn baseline_traversal_stops_before_foreign_read_edges() {
        let corpus = Corpus::from_sources(
            None,
            None,
            vec![
                SourceFile {
                    path: "docs/domain/acme/policy/start.md".to_owned(),
                    text: "---\ndescription: Start.\n---\n# Start\n\n## Required reads\n\n- general/policy/foreign\n- acme/policy/local\n".to_owned(),
                },
                SourceFile {
                    path: "docs/general/policy/foreign.md".to_owned(),
                    text: "---\ndescription: Foreign.\n---\n# Foreign\n\n## Required reads\n\n- acme/policy/unselected\n".to_owned(),
                },
                SourceFile {
                    path: "docs/domain/acme/policy/local.md".to_owned(),
                    text: "---\ndescription: Local.\n---\n# Local\n".to_owned(),
                },
                SourceFile {
                    path: "docs/domain/acme/policy/unselected.md".to_owned(),
                    text: "---\ndescription: Unselected.\n---\n# Unselected\n".to_owned(),
                },
            ],
        );
        let position = Position::Domain(DomainName::parse("acme").unwrap());
        let index = PositionIndex::parse(&position, "expanded: [acme/policy/start]\n").unwrap();
        assert_eq!(
            CompressionScope::Baseline.in_scope_ids(&position, &index, &corpus, Lens::Current),
            vec![
                SnippetId::parse("acme/policy/local").unwrap(),
                SnippetId::parse("acme/policy/start").unwrap(),
            ]
        );
    }
}
