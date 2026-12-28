//! Closure rendering (`instrukt docs get <id> --closure`) with compressed-unit
//! substitution and ambient `docs/system/` baseline deduplication.

use std::collections::BTreeSet;

use super::super::_corpus::View;
use super::super::_identity::Taxonomy;
use super::super::_position::SYSTEM;
use super::super::DocsError;
use super::_revision::graph_revision;
use super::{
    Expansion, GetRequest, Loaded, Reached, Reader, Reading, Strictness, finish, slugs, unit_error,
};
use crate::ids::{DomainName, SnippetId};
use crate::index::IndexEntry;
use crate::publication::{DomainUnit, HomeUnitResolver};

/// What a closure of `root` does with a read it cannot follow. A procedure
/// an agent is started on cannot run without what it requires; any other
/// snippet is read with what can be read.
pub(super) fn strictness(root: &Loaded<'_>) -> Strictness {
    if root.snippet.taxonomy() == Taxonomy::Procedure
        && root.snippet.current().frontmatter().entry.is_root()
    {
        Strictness::Refuse
    } else {
        Strictness::Skip
    }
}

pub(super) fn closure<'i>(
    reader: &Reader<'i>,
    req: &GetRequest<'_>,
    requested: &[&'i IndexEntry],
    warning: Option<String>,
) -> Result<Reading, DocsError> {
    let refuse = |reason: String| DocsError::ClosureRefused {
        id: req.ids.join(" "),
        reason,
    };
    if req.target.is_some() {
        return Err(refuse(
            "a closure reads the current contract; it takes no --target".into(),
        ));
    }
    let [entry] = requested else {
        return Err(refuse(format!(
            "a closure is read for exactly one snippet; {} ids were given",
            requested.len()
        )));
    };
    let root = reader.load(entry)?;
    if let View::Visible { version, .. } = root.snippet.view(reader.lens)
        && !reader
            .access
            .admits_version(entry, version.frontmatter().visibility)
    {
        return Err(DocsError::UnknownIds {
            ids: vec![entry.id.as_str().to_owned()],
            nothing_published: false,
        });
    }
    if root.snippet.is_pending() {
        return Err(refuse(format!(
            "it is pending, delivered by: {}",
            slugs(root.snippet.delivered_by())
        )));
    }
    // Follow required reads first so root-procedure `Strictness::Refuse`
    // behavior on pending/unreadable reads is preserved verbatim.
    let graph = reader.follow(std::slice::from_ref(&root), strictness(&root))?;

    let units = HomeUnitResolver::new(reader.home, reader.index);
    // Non-system closures omit already-ambient `docs/system/` baseline
    // snippets (those expanded by `docs/system/index.yaml` and their
    // transitive system closure); explicit `system/...` closures omit nothing.
    let (system_index, ambient_system) = if entry.domain != SYSTEM
        && let Ok(system_domain) = DomainName::parse(SYSTEM)
        && let Some(index) = units.index(&system_domain).map_err(unit_error)?
    {
        let mut ambient = Expansion::default();
        reader.expand(index.expanded(), &mut ambient)?;
        let ids: BTreeSet<SnippetId> = ambient
            .order
            .into_iter()
            .filter(|loaded| loaded.entry.domain == SYSTEM)
            .map(|loaded| loaded.entry.id.clone())
            .collect();
        (Some(index), ids)
    } else {
        (None, BTreeSet::new())
    };

    let mut included = Vec::new();
    let mut omitted_ambient = Vec::new();
    let mut to_render: Vec<&Loaded<'_>> = Vec::new();
    for item in &graph.items {
        match item {
            Reached::Snippet(loaded) => {
                if ambient_system.contains(&loaded.entry.id) {
                    omitted_ambient.push(loaded.entry.id.as_str().to_owned());
                } else {
                    included.push(loaded.entry.id.as_str().to_owned());
                    to_render.push(loaded.as_ref());
                }
            }
            Reached::Domain(domain) => {
                if domain.as_str() == SYSTEM && entry.domain != SYSTEM && system_index.is_some() {
                    // Bare `system` expands exclusively into ambient baseline
                    // snippets already accounted for in `omitted_ambient`.
                    continue;
                }
                included.push(domain.as_str().to_owned());
            }
            Reached::Unreadable(raw) => included.push(raw.clone()),
        }
    }

    let mut unresolved = false;
    let mut any_compressed = false;
    let mut unit_findings = BTreeSet::new();
    let mut blocks = Vec::with_capacity(to_render.len() + 1);
    let mut delivered_ids = Vec::with_capacity(to_render.len() + 1);
    for loaded in to_render.into_iter().chain(std::iter::once(&root)) {
        delivered_ids.push(loaded.entry.id.as_str().to_owned());
        let (block, failed) = match units.read_closure(&loaded.entry.id).map_err(unit_error)? {
            DomainUnit::Held(framed) => {
                any_compressed = true;
                reader.render_with_unit(loaded, Some(&framed))?
            }
            DomainUnit::Fallback(findings) => {
                unit_findings.extend(findings);
                reader.render(loaded)?
            }
            DomainUnit::Prose => reader.render(loaded)?,
        };
        unresolved |= failed;
        blocks.push(block);
    }

    let mut out = vec![
        format!("# instrukt docs get --closure: {}", entry.id.as_str()),
        format!("# Knowledge revision: {}", graph_revision(&root, &graph)),
    ];
    if !included.is_empty() {
        out.push(format!(
            "# Required reads (included): {}",
            included.join(", ")
        ));
    }
    if !omitted_ambient.is_empty() {
        out.push(format!(
            "# Ambient system reads (omitted): {}",
            omitted_ambient.join(", ")
        ));
    }
    if !graph.left_out.is_empty() {
        out.push(format!(
            "# Required reads left out: {}",
            graph.left_out.join(", ")
        ));
    }
    out.extend(warning);
    out.extend(
        unit_findings
            .into_iter()
            .map(|finding| format!("# WARNING: {finding}")),
    );
    if any_compressed {
        out.push(String::new());
        out.push(
            crate::publication::unit_legend()
                .map_err(|error| DocsError::UnitResolution(Box::new(error)))?,
        );
    }
    for block in blocks {
        out.push(String::new());
        out.push(block);
    }
    Ok(Reading {
        text: finish(out),
        unresolved,
        delivered_ids,
    })
}
