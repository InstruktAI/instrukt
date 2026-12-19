//! Release-carried platform documentation publication and inspection
//! (`project/instrukt/spec/domain/publication`).
//!
//! The `instrukt` binary carries instrukt's own platform documentation
//! (`docs/system/`, every ordinary `docs/domain/<x>/` except `company-base`,
//! and their matching `docs/_compressed/` trees) from the exact commit it was
//! built from. `instrukt install` (including every self-update) converges
//! those positions into the home under the reserved owner `instrukt-release`,
//! yielding to any position claimed by a local checkout.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::_company_base::inventory_digest;
use super::_fingerprint;
use super::_patch::{Contribution, patch};
use super::_render::{Renderer, UnitRendering};
use super::_source::Committed;
use super::_sync::{
    _gates, DOCS_LOCK, DOCS_LOCK_TIMEOUT, GlobalPlan, RETIRED_COLLECTION, global_files,
    lock_outputs, position_indexes, relative_to,
};
use super::_tree::{self, ClaimRecord};
use super::_tx::{LinkOutcome, STAGING_PREFIX, Transaction, own_destination, sweep};
use super::{
    EnsuredLink, GlobalDestination, LinkState, PublicationError, PublicationStateError, SyncError,
    SyncFinding,
};
use crate::config::{self, Configuration, Layer};
use crate::docs::{Corpus, Position, Values};
use crate::fsx::LockGuard;
use crate::home::Home;
use crate::ids::{CommitSha, DomainName, ProjectSlug};
use crate::index::GlobalIndex;
use crate::interfaces::CoreWiring;

/// Provenance recorded in `state/publication/release/record.yaml` whenever the
/// binary publishes release-carried platform documentation into a home.
///
/// Held positions are read from `state/publication/claims/` rather than
/// duplicated here so checkout takeovers never leave this record stale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseRecord {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitSha>,
    pub digest: String,
    /// Set when `instrukt-release` holds `system` on a non-development home
    /// and global agent files could not be rendered during the last install
    /// (e.g., runtime unreachable), so a subsequent `instrukt install` retries
    /// rendering them without paying that cost on already-converged installs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub globals_pending: bool,
}

impl ReleaseRecord {
    /// Loads the release publication record; `None` when release docs have
    /// not been published into `home` (or have been fully superseded).
    pub fn load(home: &Home) -> Result<Option<Self>, PublicationStateError> {
        let path = home.release_publication_record();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(PublicationStateError::Read { path, source }),
        };
        serde_yaml_ng::from_str(&text)
            .map(Some)
            .map_err(|source| PublicationStateError::Parse { path, source })
    }
}

/// Lightweight metadata for release-carried platform documentation.
///
/// Constructed from compile-time constants (`version`, `commit`, `digest`,
/// `positions`) with zero embedded-file copying or runtime hashing so
/// `instrukt install --check` and already-current `instrukt install` stay fast.
#[derive(Debug, Clone)]
pub struct ReleaseDocsManifest {
    pub positions: Vec<DomainName>,
    pub version: String,
    pub commit: Option<CommitSha>,
    pub digest: String,
}

impl ReleaseDocsManifest {
    /// Builds a manifest from compile-time position names, version, optional
    /// 40-hex source commit, and precomputed length-framed SHA-256 digest.
    pub fn from_metadata(
        positions: &[&str],
        version: &str,
        commit: Option<&str>,
        digest: &str,
    ) -> Result<Self, PublicationError> {
        let mut parsed = Vec::with_capacity(positions.len());
        for raw in positions {
            let domain = DomainName::parse(raw).map_err(|err| PublicationError::Rendering {
                file: "INSTRUKT_PLATFORM_DOCS_POSITIONS".to_owned(),
                reason: err.to_string(),
            })?;
            parsed.push(domain);
        }
        parsed.sort();
        parsed.dedup();
        let commit = parse_optional_commit(commit)?;
        Ok(Self {
            positions: parsed,
            version: version.to_owned(),
            commit,
            digest: digest.to_owned(),
        })
    }

    /// Derives a manifest from an already-materialized [`ReleaseDocsSource`].
    pub fn from_source(source: &ReleaseDocsSource) -> Self {
        Self {
            positions: source.positions.clone(),
            version: source.version.clone(),
            commit: source.commit.clone(),
            digest: source.digest.clone(),
        }
    }
}

fn parse_optional_commit(commit: Option<&str>) -> Result<Option<CommitSha>, PublicationError> {
    match commit {
        Some(raw) if !raw.is_empty() => {
            CommitSha::parse(raw)
                .map(Some)
                .map_err(|err| PublicationError::Rendering {
                    file: "INSTRUKT_SOURCE_COMMIT".to_owned(),
                    reason: err.to_string(),
                })
        }
        _ => Ok(None),
    }
}

/// Decoded release-carried platform documentation supplied by the binary.
#[derive(Debug, Clone)]
pub struct ReleaseDocsSource {
    committed: Committed,
    positions: Vec<DomainName>,
    version: String,
    commit: Option<CommitSha>,
    digest: String,
}

impl ReleaseDocsSource {
    /// Constructs a release source from canonical repo-relative `(path, bytes)`
    /// entries, computing the inventory digest at runtime.
    pub fn from_entries<'a, P: AsRef<str>>(
        files: impl IntoIterator<Item = (P, &'a [u8])>,
        version: &str,
        commit: Option<&str>,
    ) -> Result<Self, PublicationError> {
        let mut raw_slices: BTreeMap<String, &[u8]> = BTreeMap::new();
        let mut owned: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (path, bytes) in files {
            let key = path.as_ref().to_owned();
            raw_slices.insert(key.clone(), bytes);
            owned.insert(key, bytes.to_vec());
        }
        let digest = inventory_digest(&raw_slices);
        Self::finish(owned, version, commit, digest)
    }

    /// Constructs a release source using a compile-time precomputed inventory
    /// digest, skipping runtime SHA-256 hashing over the embedded tree.
    pub fn from_entries_with_digest<'a, P: AsRef<str>>(
        files: impl IntoIterator<Item = (P, &'a [u8])>,
        version: &str,
        commit: Option<&str>,
        digest: &str,
    ) -> Result<Self, PublicationError> {
        let mut owned: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (path, bytes) in files {
            owned.insert(path.as_ref().to_owned(), bytes.to_vec());
        }
        Self::finish(owned, version, commit, digest.to_owned())
    }

    fn finish(
        owned: BTreeMap<String, Vec<u8>>,
        version: &str,
        commit: Option<&str>,
        digest: String,
    ) -> Result<Self, PublicationError> {
        let commit = parse_optional_commit(commit)?;
        let committed = Committed::from_files(owned);
        let (positions, reserved) = _tree::held_positions(&committed);
        if !reserved.is_empty() {
            return Err(PublicationError::Rendering {
                file: "docs/domain".to_owned(),
                reason: format!(
                    "release platform docs contain reserved domain folder(s): {}",
                    reserved.join(", ")
                ),
            });
        }
        Ok(Self {
            committed,
            positions,
            version: version.to_owned(),
            commit,
            digest,
        })
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn commit(&self) -> Option<&CommitSha> {
        self.commit.as_ref()
    }

    pub fn inventory_digest(&self) -> &str {
        &self.digest
    }

    pub fn positions(&self) -> &[DomainName] {
        &self.positions
    }
}

/// Read-only status of one platform position during `instrukt install --check`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleasePositionStatus {
    Current,
    Stale,
    Missing,
    Superseded { owner: ProjectSlug },
    Retired,
}

/// Read-only inspection result for release-carried platform documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseDocsInspection {
    pub version: String,
    pub recorded_version: Option<String>,
    pub positions: Vec<(DomainName, ReleasePositionStatus)>,
}

impl ReleaseDocsInspection {
    /// Whether every release-owned or unclaimed carried position is current and
    /// no retired release position remains.
    pub fn is_current(&self) -> bool {
        self.positions.iter().all(|(_, status)| {
            matches!(
                status,
                ReleasePositionStatus::Current | ReleasePositionStatus::Superseded { .. }
            )
        })
    }

    /// Human-readable findings for positions that need `instrukt install`.
    pub fn findings(&self) -> Vec<String> {
        let mut missing = Vec::new();
        let mut stale = Vec::new();
        let mut retired = Vec::new();
        for (domain, status) in &self.positions {
            match status {
                ReleasePositionStatus::Missing => missing.push(domain.as_str().to_owned()),
                ReleasePositionStatus::Stale => stale.push(domain.as_str().to_owned()),
                ReleasePositionStatus::Retired => retired.push(domain.as_str().to_owned()),
                ReleasePositionStatus::Current | ReleasePositionStatus::Superseded { .. } => {}
            }
        }
        let mut out = Vec::new();
        if !missing.is_empty() {
            out.push(format!(
                "platform documentation for instrukt {} is missing ({}); run `instrukt install`",
                self.version,
                missing.join(", ")
            ));
        }
        if !stale.is_empty() {
            let from = self
                .recorded_version
                .as_deref()
                .map(|v| format!(" (installed from {v})"))
                .unwrap_or_default();
            out.push(format!(
                "platform documentation for instrukt {} is out of date{from} ({}); run `instrukt install`",
                self.version,
                stale.join(", ")
            ));
        }
        if !retired.is_empty() {
            out.push(format!(
                "retired release platform documentation remains ({}); run `instrukt install`",
                retired.join(", ")
            ));
        }
        out
    }
}

/// Outcome of converging release-carried platform documentation into a home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseDocsOutcome {
    /// Positions were published, updated, or retired.
    Published {
        positions: Vec<DomainName>,
        retired: Vec<DomainName>,
    },
    /// Every release-owned position and output was already current.
    Unchanged { positions: Vec<DomainName> },
    /// Every carried position is already claimed by a local checkout.
    Superseded { positions: Vec<DomainName> },
}

/// Result of converging release-carried platform documentation.
#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseDocsReport {
    pub outcome: ReleaseDocsOutcome,
    pub version: String,
    pub commit: Option<CommitSha>,
    pub leftovers: Vec<PathBuf>,
    pub global_files: Vec<GlobalDestination>,
    pub links: Vec<EnsuredLink>,
    pub findings: Vec<SyncFinding>,
    pub superseded: Vec<(DomainName, ProjectSlug)>,
}

/// Read-only, lock-free inspection of release-carried platform docs in `home`.
pub fn inspect_release_docs(
    home: &Home,
    manifest: &ReleaseDocsManifest,
) -> Result<ReleaseDocsInspection, PublicationError> {
    let owners = _tree::claims(home)?;
    let record = ReleaseRecord::load(home)?;
    let index_present = home.index_file().is_file();
    let record_current = record.as_ref().is_some_and(|r| {
        r.digest == manifest.digest && r.version == manifest.version && r.commit == manifest.commit
    });
    let carried: BTreeSet<&DomainName> = manifest.positions.iter().collect();
    let mut positions = Vec::new();
    for domain in &manifest.positions {
        let status = match owners.get(domain) {
            Some(owner) if !owner.is_release_owner() => ReleasePositionStatus::Superseded {
                owner: owner.clone(),
            },
            None => ReleasePositionStatus::Missing,
            Some(_) => {
                if !home.domain_dir(domain).is_dir() {
                    ReleasePositionStatus::Missing
                } else if !record_current || !index_present {
                    ReleasePositionStatus::Stale
                } else {
                    ReleasePositionStatus::Current
                }
            }
        };
        positions.push((domain.clone(), status));
    }
    for (domain, owner) in &owners {
        if owner.is_release_owner() && !carried.contains(domain) {
            positions.push((domain.clone(), ReleasePositionStatus::Retired));
        }
    }
    Ok(ReleaseDocsInspection {
        version: manifest.version.clone(),
        recorded_version: record.map(|r| r.version),
        positions,
    })
}

/// Publishes or updates release-carried platform documentation into `home`
/// under the reserved `instrukt-release` owner, yielding to checkout claims.
pub fn converge_release_docs(
    home: &Home,
    source: &ReleaseDocsSource,
    wiring: &CoreWiring,
    now: jiff::Timestamp,
) -> Result<ReleaseDocsReport, SyncError> {
    let manifest = ReleaseDocsManifest::from_source(source);
    converge_release_docs_lazy(home, &manifest, || Ok(source.clone()), wiring, now)
}

/// Like [`converge_release_docs`], but checks `Superseded` and `Unchanged`
/// fast-paths against `manifest` before invoking `load_source` so already-
/// current installs perform zero file cloning, corpus parsing, or runtime RPCs.
pub fn converge_release_docs_lazy<F>(
    home: &Home,
    manifest: &ReleaseDocsManifest,
    load_source: F,
    wiring: &CoreWiring,
    now: jiff::Timestamp,
) -> Result<ReleaseDocsReport, SyncError>
where
    F: FnOnce() -> Result<ReleaseDocsSource, PublicationError>,
{
    config::bring_current(home, &Layer::Global).map_err(PublicationError::from)?;
    let _lock = LockGuard::acquire(&home.locks_dir().join(DOCS_LOCK), DOCS_LOCK_TIMEOUT)
        .map_err(PublicationError::from)?;
    let mut leftovers = sweep(home.root())?;

    let attempt = converge_locked(home, manifest, load_source, wiring, now, &mut leftovers);
    match attempt {
        Ok(report) => Ok(report),
        Err(error) => Err(SyncError {
            error: Box::new(error),
            leftovers,
        }),
    }
}

fn converge_locked<F>(
    home: &Home,
    manifest: &ReleaseDocsManifest,
    load_source: F,
    wiring: &CoreWiring,
    now: jiff::Timestamp,
    leftovers: &mut Vec<PathBuf>,
) -> Result<ReleaseDocsReport, PublicationError>
where
    F: FnOnce() -> Result<ReleaseDocsSource, PublicationError>,
{
    let release_owner = ProjectSlug::release_owner();
    let owners = _tree::claims(home)?;
    let previous_record = ReleaseRecord::load(home)?;
    let carried: BTreeSet<&DomainName> = manifest.positions.iter().collect();

    let mut held = Vec::new();
    let mut superseded = Vec::new();
    for domain in &manifest.positions {
        match owners.get(domain) {
            Some(owner) if !owner.is_release_owner() => {
                superseded.push((domain.clone(), owner.clone()));
            }
            _ => held.push(domain.clone()),
        }
    }
    let retired: Vec<DomainName> = owners
        .iter()
        .filter(|(domain, owner)| owner.is_release_owner() && !carried.contains(domain))
        .map(|(domain, _)| domain.clone())
        .collect();

    if held.is_empty() && retired.is_empty() {
        // Every carried position is owned by a local checkout; clean up any
        // leftover release provenance record without touching checkout state.
        let record_path = home.release_publication_record();
        if record_path.exists() {
            let _outputs = lock_outputs(home)?;
            let mut tx = Transaction::begin(home.root())?;
            let root = home.root();
            let target = own_destination(root, &relative_to(root, &record_path)?)?;
            tx.remove_file(&target)?;
            leftovers.extend(tx.commit());
        }
        return Ok(ReleaseDocsReport {
            outcome: ReleaseDocsOutcome::Superseded {
                positions: superseded.iter().map(|(d, _)| d.clone()).collect(),
            },
            version: manifest.version.clone(),
            commit: manifest.commit.clone(),
            leftovers: std::mem::take(leftovers),
            global_files: Vec::new(),
            links: Vec::new(),
            findings: Vec::new(),
            superseded,
        });
    }

    let record_matches = previous_record.as_ref().is_some_and(|r| {
        r.digest == manifest.digest && r.version == manifest.version && r.commit == manifest.commit
    });
    let holds_system = held
        .iter()
        .any(|d| Position::of_domain(d) == Position::System);
    let all_held_present = held.iter().all(|domain| {
        owners
            .get(domain)
            .is_some_and(ProjectSlug::is_release_owner)
            && home.domain_dir(domain).is_dir()
    });
    let globals_current = !holds_system
        || home.is_development()
        || wiring.configured_runtimes.is_none()
        || !previous_record.as_ref().is_some_and(|r| r.globals_pending);
    if record_matches
        && retired.is_empty()
        && all_held_present
        && home.index_file().is_file()
        && globals_current
    {
        return Ok(ReleaseDocsReport {
            outcome: ReleaseDocsOutcome::Unchanged { positions: held },
            version: manifest.version.clone(),
            commit: manifest.commit.clone(),
            leftovers: std::mem::take(leftovers),
            global_files: Vec::new(),
            links: Vec::new(),
            findings: Vec::new(),
            superseded,
        });
    }

    let source = load_source()?;

    let (index, undigested, retire_collection) = GlobalIndex::load_for_publication(home)?
        .unwrap_or_else(|| (GlobalIndex::default(), Vec::new(), true));
    let mut findings: Vec<SyncFinding> = index
        .snippets
        .iter()
        .filter(|entry| undigested.contains(&entry.id) && !entry.source_project.is_release_owner())
        .map(|entry| SyncFinding::EntryUndigested {
            id: entry.id.clone(),
            owner: entry.source_project.clone(),
        })
        .collect();

    let corpus = Corpus::from_sources(
        Some(release_owner.clone()),
        Some(home),
        source.committed.doc_sources(),
    );
    let mut contribution = Contribution::of(&release_owner, &corpus, &held);
    contribution.record_lineage(&source.committed, &corpus);
    let patched =
        patch(&index, &owners, &contribution).map_err(|claim| PublicationError::Rendering {
            file: home.index_file().display().to_string(),
            reason: claim.to_string(),
        })?;

    let config = Configuration::load(home, None)?;
    let values = Values::publish(&config, wiring.caller_identity.as_deref());
    let owned: BTreeSet<DomainName> = held.iter().cloned().collect();
    let indexes = position_indexes(home, &source.committed, &held, &owners, &release_owner)?;
    let renderer = Renderer {
        home,
        project: &release_owner,
        tree: &source.committed,
        corpus: &corpus,
        owned: &owned,
        index: &patched,
        indexes: &indexes,
        values: &values,
        units: UnitRendering::Compressed,
    };
    let cached_globals = if holds_system && !home.is_development() {
        match _gates::check_global_budgets(home, &renderer)? {
            Ok(cached) => cached,
            Err(refusal) => {
                return Err(PublicationError::Rendering {
                    file: "docs/system".to_owned(),
                    reason: refusal.to_string(),
                });
            }
        }
    } else {
        BTreeMap::new()
    };
    let GlobalPlan {
        global,
        copies,
        settings,
        links: planned_links,
        findings: global_findings,
    } = if !home.is_development() && holds_system {
        let answer = wiring
            .configured_runtimes
            .as_ref()
            .map(|runtimes| runtimes.configured(home, &config::Env::from_process()));
        global_files(home, &renderer, answer, cached_globals)?
    } else {
        GlobalPlan::default()
    };
    let globals_pending = holds_system
        && !home.is_development()
        && (wiring.configured_runtimes.is_none()
            || global_findings
                .iter()
                .any(|f| matches!(f, SyncFinding::RuntimeUnreachable { .. })));
    findings.extend(global_findings);

    // Preflight every home-owned target before entering the transaction.
    let root = home.root();
    let in_home = |path: &Path| own_destination(root, &relative_to(root, path)?);
    let mut preflight_targets: Vec<PathBuf> = held
        .iter()
        .chain(retired.iter())
        .flat_map(|d| [home.domain_dir(d), _tree::claim_path(home, d)])
        .collect();
    if retire_collection {
        preflight_targets.push(home.docs_dir().join(RETIRED_COLLECTION));
    }
    preflight_targets.push(home.index_file());
    preflight_targets.push(home.release_publication_record());
    if let Some(commit) = &source.commit {
        preflight_targets.extend(_fingerprint::record_paths(home, commit));
    }
    preflight_targets.extend(copies.iter().map(|(path, _)| path.clone()));
    for target in &preflight_targets {
        in_home(target)?;
    }

    let _outputs = lock_outputs(home)?;
    let mut tx = Transaction::begin(root)?;
    let write_result =
        (|| -> Result<(Vec<GlobalDestination>, Vec<EnsuredLink>), PublicationError> {
            let staging =
                crate::fsx::temp_dir_in(tempfile::Builder::new().prefix(STAGING_PREFIX), root)
                    .map_err(|source| PublicationError::Io {
                        path: root.to_path_buf(),
                        source,
                    })?;
            if retire_collection {
                tx.remove_dir(&in_home(&home.docs_dir().join(RETIRED_COLLECTION))?)?;
            }
            for domain in &held {
                let needs_swap = !record_matches
                    || owners.get(domain).is_none_or(|o| !o.is_release_owner())
                    || !home.domain_dir(domain).is_dir();
                if needs_swap {
                    let staged = staging.path().join(domain.as_str());
                    _tree::stage_position(
                        &source.committed,
                        &Position::of_domain(domain),
                        &staged,
                    )?;
                    _tree::stage_units(&source.committed, &Position::of_domain(domain), &staged)?;
                    tx.replace_dir(&staged, &in_home(&home.domain_dir(domain))?)?;
                }
                let claim = ClaimRecord {
                    position: domain.clone(),
                    owner: release_owner.clone(),
                };
                let text = serde_yaml_ng::to_string(&claim).map_err(PublicationError::Render)?;
                tx.write(&in_home(&_tree::claim_path(home, domain))?, text.as_bytes())?;
            }
            for domain in &retired {
                tx.remove_dir(&in_home(&home.domain_dir(domain))?)?;
                tx.remove_file(&in_home(&_tree::claim_path(home, domain))?)?;
            }

            let index_text =
                serde_yaml_ng::to_string(&patched).map_err(PublicationError::Render)?;
            tx.write(&in_home(&home.index_file())?, index_text.as_bytes())?;

            let mut written_globals = Vec::new();
            for file in &global {
                let written = tx.write(&file.at, file.text.as_bytes())?;
                written_globals.push(GlobalDestination {
                    path: file.path.clone(),
                    runtime: file.runtime.clone(),
                    instances: file.instances.clone(),
                    written,
                });
            }
            for (path, bytes) in &settings {
                tx.write(path, bytes)?;
            }
            for (path, text) in &copies {
                tx.write(&in_home(path)?, text.as_bytes())?;
            }
            let mut ensured_links = Vec::new();
            for (link, target) in &planned_links {
                let state = match tx.ensure_link(link, target)? {
                    LinkOutcome::Made => LinkState::Made,
                    LinkOutcome::Repaired => LinkState::Repaired,
                    LinkOutcome::Current => LinkState::Current,
                };
                ensured_links.push(EnsuredLink {
                    path: link.clone(),
                    target: target.clone(),
                    state,
                });
            }

            if let Some(commit) = &source.commit
                && !held.is_empty()
            {
                let (fingerprint, degraded) =
                    _fingerprint::compute(home, &patched, &release_owner, commit)?;
                findings.extend(
                    degraded
                        .into_iter()
                        .map(|finding| SyncFinding::FingerprintUnitDegraded { finding }),
                );
                for (path, bytes) in _fingerprint::records(home, &fingerprint, now)? {
                    tx.write(&in_home(&path)?, &bytes)?;
                }
            }

            if held.is_empty() {
                tx.remove_file(&in_home(&home.release_publication_record())?)?;
            } else {
                let record = ReleaseRecord {
                    version: source.version.clone(),
                    commit: source.commit.clone(),
                    digest: source.digest.clone(),
                    globals_pending,
                };
                let text = serde_yaml_ng::to_string(&record).map_err(PublicationError::Render)?;
                tx.write(
                    &in_home(&home.release_publication_record())?,
                    text.as_bytes(),
                )?;
            }
            Ok((written_globals, ensured_links))
        })();

    let (written_globals, ensured_links) = match write_result {
        Ok(done) => done,
        Err(err) => {
            tx.rollback();
            return Err(err);
        }
    };
    let changed = tx.changed();
    leftovers.extend(tx.commit());
    let outcome = if changed {
        tracing::info!(
            event = "release_docs_published",
            version = %source.version,
            positions = held.len(),
            retired = retired.len(),
        );
        ReleaseDocsOutcome::Published {
            positions: held,
            retired,
        }
    } else {
        ReleaseDocsOutcome::Unchanged { positions: held }
    };
    Ok(ReleaseDocsReport {
        outcome,
        version: source.version.clone(),
        commit: source.commit.clone(),
        leftovers: std::mem::take(leftovers),
        global_files: written_globals,
        links: ensured_links,
        findings,
        superseded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_FILES: &[(&str, &[u8])] = &[
        (
            "docs/domain/general/index.yaml",
            b"description: General rules.\ncompression: off\nexpanded:\n  - general/policy/sample\n",
        ),
        (
            "docs/domain/general/policy/sample.md",
            b"---\ndescription: Sample.\n---\n\n# Sample\n\nFollow sample.\n",
        ),
    ];

    #[test]
    fn fingerprint_recorded_only_when_release_source_has_commit() {
        let now = jiff::Timestamp::from_second(1_770_000_000).unwrap();
        let wiring = CoreWiring::default();

        // Without a source commit (development build), no fingerprint is written.
        let dev_dir = tempfile::tempdir().unwrap();
        let dev_home = Home::at_user_home(dev_dir.path().to_path_buf());
        let dev_source =
            ReleaseDocsSource::from_entries(SAMPLE_FILES.iter().copied(), "0.1.0", None).unwrap();
        converge_release_docs(&dev_home, &dev_source, &wiring, now).unwrap();
        assert!(
            super::super::EvalFingerprint::current(&dev_home)
                .unwrap()
                .is_none()
        );

        // With a source commit (release build), fingerprint records under `instrukt-release`.
        let rel_dir = tempfile::tempdir().unwrap();
        let rel_home = Home::at_user_home(rel_dir.path().to_path_buf());
        let sha = "a".repeat(40);
        let rel_source = ReleaseDocsSource::from_entries(
            SAMPLE_FILES.iter().copied(),
            "0.1.0+edge.aaaaaaaaaaaa",
            Some(&sha),
        )
        .unwrap();
        converge_release_docs(&rel_home, &rel_source, &wiring, now).unwrap();
        let current = super::super::EvalFingerprint::current(&rel_home)
            .unwrap()
            .unwrap();
        assert_eq!(current.project.as_str(), "instrukt-release");
        assert_eq!(current.commit.as_str(), sha);
    }

    const SYSTEM_SAMPLE_FILES: &[(&str, &[u8])] = &[
        (
            "docs/system/index.yaml",
            b"compression: off\nexpanded:\n  - system/policy/rule\n",
        ),
        (
            "docs/system/policy/rule.md",
            b"---\ndescription: System rule.\n---\n\n# Rule\n\nFollow rule.\n",
        ),
    ];

    struct CountingRuntimes {
        calls: std::sync::atomic::AtomicUsize,
        reachable: bool,
    }

    impl crate::interfaces::ConfiguredAgentRuntimes for CountingRuntimes {
        fn configured(&self, _home: &Home, _env: &crate::config::Env) -> crate::interfaces::Answer {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.reachable {
                crate::interfaces::Answer::Reported(Vec::new())
            } else {
                crate::interfaces::Answer::Unreachable {
                    runtime: "t3".to_owned(),
                    cause: "offline".to_owned(),
                }
            }
        }
    }

    #[test]
    fn unchanged_fast_path_skips_file_load_and_runtime_query_unless_globals_pending() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let now = jiff::Timestamp::from_second(1_770_000_000).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let source =
            ReleaseDocsSource::from_entries(SYSTEM_SAMPLE_FILES.iter().copied(), "0.1.0", None)
                .unwrap();
        let manifest = ReleaseDocsManifest::from_source(&source);

        // First install with unreachable runtime marks `globals_pending = true`.
        let offline = Arc::new(CountingRuntimes {
            calls: AtomicUsize::new(0),
            reachable: false,
        });
        let offline_wiring = CoreWiring {
            configured_runtimes: Some(offline.clone()),
            ..CoreWiring::default()
        };
        let first = converge_release_docs_lazy(
            &home,
            &manifest,
            || Ok(source.clone()),
            &offline_wiring,
            now,
        )
        .unwrap();
        assert!(matches!(
            first.outcome,
            ReleaseDocsOutcome::Published { .. }
        ));
        assert_eq!(offline.calls.load(Ordering::SeqCst), 1);
        assert!(ReleaseRecord::load(&home).unwrap().unwrap().globals_pending);

        // Next install with reachable runtime retries global rendering and clears `globals_pending`.
        let online = Arc::new(CountingRuntimes {
            calls: AtomicUsize::new(0),
            reachable: true,
        });
        let online_wiring = CoreWiring {
            configured_runtimes: Some(online.clone()),
            ..CoreWiring::default()
        };
        let loads = AtomicUsize::new(0);
        let second = converge_release_docs_lazy(
            &home,
            &manifest,
            || {
                loads.fetch_add(1, Ordering::SeqCst);
                Ok(source.clone())
            },
            &online_wiring,
            now,
        )
        .unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        assert_eq!(online.calls.load(Ordering::SeqCst), 1);
        assert!(!ReleaseRecord::load(&home).unwrap().unwrap().globals_pending);
        assert!(matches!(
            second.outcome,
            ReleaseDocsOutcome::Published { .. }
        ));

        // Subsequent install hits the `Unchanged` fast-path: zero file loads, zero runtime queries.
        let third = converge_release_docs_lazy(
            &home,
            &manifest,
            || {
                loads.fetch_add(1, Ordering::SeqCst);
                Ok(source.clone())
            },
            &online_wiring,
            now,
        )
        .unwrap();
        assert!(matches!(
            third.outcome,
            ReleaseDocsOutcome::Unchanged { .. }
        ));
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        assert_eq!(online.calls.load(Ordering::SeqCst), 1);
    }
}
