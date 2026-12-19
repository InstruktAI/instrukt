//! Delivery fold composed with feature-spec `binding_reservations` upkeep.
//!
//! `specs` depends on `docs` (never the reverse): this module reads the
//! pre-fold use-case inventory and test bindings, plans the docs fold in
//! memory, updates `binding_reservations` for every surviving snippet whose
//! pending use-case claims are being activated, and hands the combined plan
//! back to `docs` to apply atomically after full confinement preflight.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_yaml_ng::Value;

use crate::docs::{self, Corpus, DocsError, FoldOutcome};
use crate::ids::TodoSlug;

use super::{BindingSet, Claim, Inventory};

/// Folds `slug`'s pending documentation carriers and reconciles feature-spec
/// `binding_reservations` in one preflighted operation: any refusal writes
/// nothing.
pub fn fold(repo_root: &Path, slug: &TodoSlug) -> Result<FoldOutcome, DocsError> {
    let started = Instant::now();
    let mut folded = docs::plan_fold(repo_root, slug)?;
    let corpus = Corpus::from_sources(
        crate::config::project_slug(&folded.root)?,
        None,
        folded.sources.clone(),
    );
    let inventory = Inventory::read(&corpus);
    let bindings = if inventory
        .use_cases()
        .iter()
        .any(|case| case.claim() == &Claim::Held(slug.clone()))
    {
        BindingSet::read(&folded.root).map_err(|error| DocsError::FoldRefused {
            path: folded.root.clone(),
            reason: error.to_string(),
        })?
    } else {
        BindingSet::default()
    };
    let originals: BTreeMap<String, String> = folded
        .sources
        .iter()
        .map(|file| (file.path.clone(), file.text.clone()))
        .collect();
    for snippet in corpus.snippets() {
        let file = snippet.path().to_string_lossy().to_string();
        let text = match folded.changes.get(&file) {
            Some(Some(text)) => text,
            Some(None) => continue,
            None => match originals.get(&file) {
                Some(text) => text,
                None => continue,
            },
        };
        if let Some(text) = reserve_bindings(&file, text, slug, &inventory, &bindings)? {
            folded.changes.insert(file, Some(text));
        }
    }
    docs::apply_fold(&folded.root, slug, folded.changes, started)
}

/// Activation removes visibility markers; binding ownership has an independent lifetime.
fn reserve_bindings(
    file: &str,
    text: &str,
    slug: &TodoSlug,
    inventory: &Inventory,
    bindings: &BindingSet,
) -> Result<Option<String>, DocsError> {
    let (frontmatter, body) = docs::split_frontmatter(text);
    let mut mapping = docs::parse_mapping(frontmatter).ok_or_else(|| DocsError::FoldRefused {
        path: PathBuf::from(file),
        reason: "frontmatter is not a mapping".into(),
    })?;
    let original = mapping.get("binding_reservations").cloned();
    let mut reservations = match &original {
        Some(Value::Mapping(map)) => map.clone(),
        None => serde_yaml_ng::Mapping::new(),
        Some(_) => {
            return Err(DocsError::FoldRefused {
                path: PathBuf::from(file),
                reason: "binding_reservations must map use-case ids to todo slugs".into(),
            });
        }
    };
    for case in inventory
        .use_cases()
        .iter()
        .filter(|case| case.file() == Path::new(file) && case.claim() == &Claim::Held(slug.clone()))
    {
        let key = Value::String(case.reference().use_case.to_string());
        let bound = bindings
            .bindings()
            .iter()
            .any(|binding| binding.is_attached() && binding.use_case() == Some(case.reference()));
        if bound {
            reservations.remove(&key);
        } else {
            reservations.insert(key, Value::String(slug.to_string()));
        }
    }
    if reservations.is_empty() {
        mapping.remove("binding_reservations");
    } else {
        mapping.insert(
            Value::String("binding_reservations".into()),
            Value::Mapping(reservations),
        );
    }
    if mapping.get("binding_reservations") == original.as_ref() {
        return Ok(None);
    }
    let yaml = serde_yaml_ng::to_string(&mapping).map_err(|error| DocsError::FoldRefused {
        path: PathBuf::from(file),
        reason: error.to_string(),
    })?;
    Ok(Some(format!("---\n{yaml}---\n{body}")))
}
