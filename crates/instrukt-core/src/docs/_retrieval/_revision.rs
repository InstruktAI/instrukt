//! The revision of published knowledge: a digest a reader compares with the
//! one an earlier reading was made at, to know whether to read again.
//!
//! It covers the current prose each snippet's reader is given, before any
//! configured value resolves: a value depends on the caller's checkout and
//! session, so two callers would never agree on the same publication.

use sha2::{Digest as _, Sha256};

use super::super::_corpus::View;
use super::super::_render::{Values, lensed};
use super::super::DocsError;
use super::_closure::strictness;
use super::{Graph, Lens, Loaded, Reached, ReadAccess, Reader, readable_index};
use crate::config::company_key_from_repository;
use crate::home::Home;
use crate::ids::{ProjectSlug, SnippetId};
use crate::index::{GlobalIndex, IndexScope};

/// The hexadecimal digits a revision shows: enough that two publications of
/// one closure never share one, short enough to state in every delivery.
const SHOWN: usize = 12;

/// Collects what a reading covers, each part with its length, so that no
/// two different readings run together into the same bytes.
struct Revision(Sha256);

impl Revision {
    fn new() -> Self {
        Self(Sha256::new())
    }

    fn part(&mut self, text: &str) {
        self.0.update((text.len() as u64).to_be_bytes());
        self.0.update(text.as_bytes());
    }

    fn snippet(&mut self, loaded: &Loaded<'_>) {
        self.part(loaded.entry.id.as_str());
        if let View::Visible { version, .. } = loaded.snippet.view(Lens::Current) {
            self.part(&lensed(version.body(), Lens::Current));
        }
    }

    fn shown(self) -> String {
        let mut hex = format!("{:x}", self.0.finalize());
        hex.truncate(SHOWN);
        hex
    }
}

/// The revision of a closure of `root` that reached `graph`: every snippet
/// in it, the ones a rendering omits as ambient included, and every read it
/// had to leave out.
pub(super) fn graph_revision(root: &Loaded<'_>, graph: &Graph<'_>) -> String {
    let mut revision = Revision::new();
    revision.snippet(root);
    for item in &graph.items {
        match item {
            Reached::Snippet(loaded) => revision.snippet(loaded),
            Reached::Domain(domain) => revision.part(domain.as_str()),
            Reached::Unreadable(raw) => revision.part(raw),
        }
    }
    for left_out in &graph.left_out {
        revision.part(left_out);
    }
    revision.shown()
}

/// The revision `docs get <id> --closure` states to a caller with `access`,
/// without rendering the closure. Fails where that read would refuse.
pub fn closure_revision(
    home: &Home,
    id: &SnippetId,
    access: &ReadAccess,
) -> Result<String, DocsError> {
    let index = published(home, id.as_str())?;
    let reader = reader(home, &index, access);
    let unknown = || DocsError::UnknownIds {
        ids: vec![id.as_str().to_owned()],
        nothing_published: false,
    };
    let entry = index
        .snippets
        .iter()
        .find(|entry| &entry.id == id && access.admits(entry))
        .ok_or_else(unknown)?;
    let root = reader.load(entry)?;
    if root.snippet.is_pending() {
        return Err(DocsError::ClosureRefused {
            id: id.as_str().to_owned(),
            reason: "it is pending".into(),
        });
    }
    let graph = reader.follow(std::slice::from_ref(&root), strictness(&root))?;
    Ok(graph_revision(&root, &graph))
}

/// The revision of everything `company` publishes about itself, and of
/// nothing any other project publishes.
pub fn company_revision(home: &Home, company: &ProjectSlug) -> Result<String, DocsError> {
    let access = ReadAccess::Company(company.clone());
    let index = published(home, company.as_str())?;
    let reader = reader(home, &index, &access);
    let mut own: Vec<_> = index
        .snippets
        .iter()
        .filter(|entry| {
            entry.scope == IndexScope::Local
                && entry.delivered_by.is_empty()
                && company_key_from_repository(&entry.source_project).as_ref() == Some(company)
        })
        .collect();
    own.sort_by(|a, b| a.id.cmp(&b.id));
    let mut revision = Revision::new();
    for entry in own {
        revision.part(&entry.description);
        revision.snippet(&reader.load(entry)?);
    }
    Ok(revision.shown())
}

fn published(home: &Home, wanted: &str) -> Result<GlobalIndex, DocsError> {
    readable_index(home)?
        .0
        .ok_or_else(|| DocsError::UnknownIds {
            ids: vec![wanted.to_owned()],
            nothing_published: true,
        })
}

fn reader<'i>(home: &'i Home, index: &'i GlobalIndex, access: &'i ReadAccess) -> Reader<'i> {
    Reader {
        home,
        index,
        values: Values::committed(),
        lens: Lens::Current,
        target: None,
        access,
    }
}
