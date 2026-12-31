//! What adoption reads of publication before anything is published
//! (`docs/project/spec/feature/repository/project-initialization.md`, "The
//! claims report", "The project schema", "Kept instructions"): the claims a
//! repository's first sync would make, a published domain's `schema.yaml`,
//! and whether a project file is one publication wrote. Nothing here writes.

use std::path::{Path, PathBuf};

use super::_agents::targets;
use super::_tree;
use super::PublicationError;
use crate::docs::{
    DomainIndex, INDEX_FILE, Position, SCHEMA_FILE, SYSTEM, is_reserved_domain_folder,
};
use crate::home::Home;
use crate::ids::{DomainName, ProjectSlug};
use crate::interfaces::{Answer, ConfiguredAgentRuntimes};

/// Who holds a position a repository's first sync would claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimStatus {
    /// No project owns it: the sync claims it.
    Free,
    /// This project owns it already.
    Ours,
    /// Release-carried platform documentation holds it: a checkout sync
    /// supersedes the release copy cleanly.
    Release { version: Option<String> },
    /// Another project owns it: the sync would be refused.
    OwnedBy(ProjectSlug),
}

/// Whether the first sync would render the global agent files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalFiles {
    /// The repository holds no `docs/system/`.
    NotHeld,
    /// `docs/system/` is owned by another project; the sync would be
    /// refused.
    OwnedElsewhere(ProjectSlug),
    /// The sync writes the global file of each agent runtime the selected
    /// runtime reports as configured, whatever the file holds.
    Rendered {
        /// Each file, with its runtime and the instances it serves.
        files: Vec<PlannedGlobalFile>,
        targets: Vec<super::InstructionTarget>,
    },
    /// The selected runtime cannot be asked: the sync would write no global
    /// file until it can.
    Unreachable { runtime: String, cause: String },
}

/// One global agent file the first sync will write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedGlobalFile {
    pub runtime: String,
    pub path: PathBuf,
    pub instances: Vec<String>,
}

/// The claims a repository's first sync would make, read from its working
/// tree and the computer's ownership record. It claims nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimsPreview {
    /// Each position the working tree holds, `system` first, then the
    /// domains by name.
    pub positions: Vec<(Position, ClaimStatus)>,
    /// Each `docs/domain/<x>/` the working tree holds under a reserved
    /// name: the sync would refuse it.
    pub reserved: Vec<String>,
    pub global_files: GlobalFiles,
}

impl ClaimsPreview {
    /// Whether the repository holds anything it would publish.
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty() && self.reserved.is_empty()
    }
}

/// The claims the repository whose working tree is `root`, declaring
/// `project`, would make on this computer.
/// The global agent files come from what `runtimes`, the selected runtime's
/// adapter, reports, as the sync asks it.
pub fn preview_claims(
    home: &Home,
    root: &Path,
    project: &ProjectSlug,
    runtimes: Option<&dyn ConfiguredAgentRuntimes>,
) -> Result<ClaimsPreview, PublicationError> {
    let guest = crate::config::Configuration::load_global(home)?.installation_guest()?;
    let owners = _tree::claims(home)?;
    let release_version = super::ReleaseRecord::load(home)?.map(|r| r.version);
    let status = |domain: &DomainName| match owners.get(domain) {
        None => ClaimStatus::Free,
        Some(owner) if owner == project => ClaimStatus::Ours,
        Some(owner) if owner.is_release_owner() => ClaimStatus::Release {
            version: release_version.clone(),
        },
        Some(owner) => ClaimStatus::OwnedBy(owner.clone()),
    };
    let mut positions = Vec::new();
    let mut reserved = Vec::new();
    if holds_files(&root.join(Position::System.dir()))?
        && let Ok(system) = DomainName::parse(SYSTEM)
    {
        positions.push((Position::System, status(&system)));
    }
    let domains = root.join("docs/domain");
    let mut names = Vec::new();
    match std::fs::read_dir(&domains) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|source| PublicationError::Io {
                    path: domains.clone(),
                    source,
                })?;
                if super::_source::ordinary_entry(root, &entry.path())
                    && holds_files(&entry.path())?
                {
                    names.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(PublicationError::Io {
                path: domains,
                source,
            });
        }
    }
    names.sort();
    for name in names {
        if is_reserved_domain_folder(&name) {
            reserved.push(format!("docs/domain/{name}/"));
        } else if let Ok(domain) = DomainName::parse(&name) {
            if guest && working_tree_domain_is_host(root, &domain)? {
                continue;
            }
            let claim = status(&domain);
            positions.push((Position::Domain(domain), claim));
        }
    }
    let mut release_owns_system = false;
    if !home.is_development() && !positions.is_empty() {
        for (domain, owner) in &owners {
            if Position::of_domain(domain) == Position::System
                && owner.is_release_owner()
                && super::home_position_index(home, domain)?.is_some()
            {
                release_owns_system = true;
                break;
            }
        }
    }
    let global_files = match positions.iter().find(|(p, _)| *p == Position::System) {
        None if release_owns_system => rendered_global_files(home, runtimes)?,
        None => GlobalFiles::NotHeld,
        Some((_, ClaimStatus::OwnedBy(owner))) => GlobalFiles::OwnedElsewhere(owner.clone()),
        Some(_) => rendered_global_files(home, runtimes)?,
    };
    Ok(ClaimsPreview {
        positions,
        reserved,
        global_files,
    })
}

/// The global files the first sync writes: those of the configured
/// runtimes, as the selected runtime reports them.
fn rendered_global_files(
    home: &Home,
    runtimes: Option<&dyn ConfiguredAgentRuntimes>,
) -> Result<GlobalFiles, PublicationError> {
    let Some(runtimes) = runtimes else {
        return Ok(GlobalFiles::Rendered {
            files: Vec::new(),
            targets: Vec::new(),
        });
    };
    Ok(
        match runtimes.configured(home, &crate::config::Env::from_process()) {
            Answer::Unreachable { runtime, cause } => GlobalFiles::Unreachable { runtime, cause },
            Answer::Reported(instances) => {
                let targets = targets(&instances)?;
                GlobalFiles::Rendered {
                    files: targets
                        .files
                        .into_iter()
                        .map(|file| PlannedGlobalFile {
                            runtime: file.runtime.clone(),
                            path: file.path(),
                            instances: file.instances,
                        })
                        .collect(),
                    targets: targets.instances,
                }
            }
        },
    )
}

/// Whether the working tree's `docs/domain/<domain>/index.yaml` sets `publish: host`.
fn working_tree_domain_is_host(root: &Path, domain: &DomainName) -> Result<bool, PublicationError> {
    let path = root
        .join(Position::Domain(domain.clone()).dir())
        .join(INDEX_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(PublicationError::Io { path, source }),
    };
    Ok(DomainIndex::parse(&text).is_ok_and(|index| index.publish.is_host()))
}

/// Whether `dir` holds at least one file, at any depth.
pub(super) fn holds_files(dir: &Path) -> Result<bool, PublicationError> {
    if !dir.is_dir() {
        return Ok(false);
    }
    for entry in walkdir::WalkDir::new(dir) {
        let entry = entry.map_err(|err| PublicationError::Io {
            path: err.path().unwrap_or(dir).to_path_buf(),
            source: crate::fsx::walk_error_into_io(err),
        })?;
        if !entry.file_type().is_dir() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What the computer publishes of a domain's `schema.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishedSchema {
    /// The domain is not published on this computer.
    NotPublished,
    /// The domain is published without a `schema.yaml`.
    NoSchema,
    /// The published `schema.yaml`'s bytes.
    Schema(Vec<u8>),
}

/// The `schema.yaml` the computer publishes for `domain`.
pub fn published_schema(
    home: &Home,
    domain: &DomainName,
) -> Result<PublishedSchema, PublicationError> {
    if !_tree::claims(home)?.contains_key(domain) {
        return Ok(PublishedSchema::NotPublished);
    }
    let path = home.domain_dir(domain).join(SCHEMA_FILE);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(PublishedSchema::Schema(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(PublishedSchema::NoSchema),
        Err(source) => Err(PublicationError::Io { path, source }),
    }
}
