//! The published tree in the home: the ownership record of the published
//! positions, staging a project's positions from its committed files, and
//! the per-project record of what a publication wrote outside the home.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::_source::{Committed, safe_relative};
use super::PublicationError;
use crate::docs::{Position, is_reserved_domain_folder};
use crate::home::Home;
use crate::ids::{DomainName, ProjectSlug};

/// One claim of the ownership record: the project that owns a published
/// position on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ClaimRecord {
    /// The position, by the domain name it is addressed by (`system` for
    /// `docs/system/`).
    pub position: DomainName,
    pub owner: ProjectSlug,
}

/// Where the claim on the position `domain` addresses is recorded.
pub(super) fn claim_path(home: &Home, domain: &DomainName) -> PathBuf {
    home.claims_dir().join(format!("{}.yaml", domain.as_str()))
}

/// Project positions have a namespace separate from domain claims.
pub(super) fn project_claim_path(home: &Home, project: &ProjectSlug) -> PathBuf {
    home.claims_dir()
        .join("project")
        .join(format!("{project}.yaml"))
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ProjectClaimRecord {
    pub project: ProjectSlug,
    pub owner: ProjectSlug,
}

impl ProjectClaimRecord {
    pub(super) fn load(
        home: &Home,
        project: &ProjectSlug,
    ) -> Result<Option<Self>, PublicationError> {
        let path = project_claim_path(home, project);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(PublicationError::Io { path, source }),
        };
        serde_yaml_ng::from_str(&text)
            .map(Some)
            .map_err(|source| PublicationError::Parse { path, source })
    }
}

/// Every claimed position's owner, by the domain name it is addressed by.
pub(super) fn claims(home: &Home) -> Result<BTreeMap<DomainName, ProjectSlug>, PublicationError> {
    Ok(super::position_owners(home)?)
}

/// The published positions the committed tree holds, by the domain name
/// each is addressed by: `system` for `docs/system/`, `<x>` for each
/// `docs/domain/<x>/`. Folders with a reserved name come back apart, for
/// the sync to refuse; a folder whose name is no domain name is left to
/// validation, which reports its files.
pub(super) fn held_positions(committed: &Committed) -> (Vec<DomainName>, Vec<String>) {
    let mut held = std::collections::BTreeSet::new();
    let mut reserved = std::collections::BTreeSet::new();
    if committed.below("docs/system/").next().is_some()
        && let Ok(system) = DomainName::parse(crate::docs::SYSTEM)
    {
        held.insert(system);
    }
    for (rel, _) in committed.below("docs/domain/") {
        let Some((folder, _)) = rel.split_once('/') else {
            continue;
        };
        if is_reserved_domain_folder(folder) {
            reserved.insert(format!("docs/domain/{folder}/"));
        } else if let Ok(domain) = DomainName::parse(folder) {
            held.insert(domain);
        }
    }
    (held.into_iter().collect(), reserved.into_iter().collect())
}

/// Stages one complete position, including companions and position files.
pub(super) fn stage_position(
    committed: &Committed,
    position: &Position,
    staged: &Path,
) -> Result<(), PublicationError> {
    let prefix = format!("{}/", position.dir());
    crate::fsx::create_dir_all(staged).map_err(|source| PublicationError::Io {
        path: staged.to_path_buf(),
        source,
    })?;
    stage_files(committed.below(&prefix), staged)
}

/// Stages the units of `position` — every file below its place for units,
/// checked by the sync before staging — into `staged/_compressed/`, at each
/// unit's path relative to that place.
pub(super) fn stage_units(
    committed: &Committed,
    position: &Position,
    staged: &Path,
) -> Result<(), PublicationError> {
    let prefix = format!("{}/", super::_units::position_place(position));
    let place = staged.join(super::_units::RESERVED);
    stage_files(committed.below(&prefix), &place)
}

/// Writes staged files directly into a private directory: a staging one that is
/// later swapped into place whole by [`super::_tx::Transaction::replace_dir`],
/// or the temporary checkout a sync validates and drops.
///
/// Atomic reader visibility comes from swapping the freshly populated directory
/// with a single rename while still enforcing the `fsx` write fence on each
/// file. Staged files are intentionally written without per-file `sync_all`
/// (`F_FULLFSYNC` on macOS) because published docs are regenerable outputs and
/// per-file barriers cost hundreds of serial disk flushes; only the
/// transaction's subsequent `atomic_write` metadata commits (`index.yaml`,
/// claims, release record) are individually synced to disk.
pub(super) fn stage_files<'a>(
    entries: impl Iterator<Item = (&'a str, &'a [u8])>,
    root: &Path,
) -> Result<(), PublicationError> {
    let mut created_dirs = BTreeSet::new();
    for (rel, bytes) in entries {
        let path = root.join(safe_relative(rel)?);
        if let Some(parent) = path.parent()
            && created_dirs.insert(parent.to_path_buf())
        {
            crate::fsx::create_dir_all(parent).map_err(|source| PublicationError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        crate::fsx::write(&path, bytes).map_err(|source| PublicationError::Io { path, source })?;
    }
    Ok(())
}

/// Where an earlier release recorded the repository files one project's
/// publication wrote. Nothing reads it: the next sync that publishes
/// deletes it.
pub(super) fn earlier_outputs_record(home: &Home, project: &ProjectSlug) -> PathBuf {
    home.publication_outputs_dir()
        .join(format!("{}.yaml", project.as_str()))
}
