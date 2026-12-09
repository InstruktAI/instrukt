//! Workspace host of `general/spec/source-records`, read-time extraction status,
//! and one-way v1→v2 envelope conversion at the upgrade boundary.

use std::{
    collections::BTreeSet,
    fmt, fs,
    num::NonZeroU64,
    path::{Component, Path, PathBuf},
};

use jiff::Timestamp;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest as _, Sha256};

use crate::{
    fsx,
    home::{Home, Opening, WORKSPACE_LOCK_FILE_NAME, WORKSPACES_DIR_NAME},
    ids::{CommitSha, SnippetId},
};

use super::{
    _model::{MigratedMetadata, canonical, ordered},
    _store::{
        Diagnostic, LOCK_WAIT, METADATA_FILE, entries, exists, read_bounded_envelope, write_yaml,
    },
    Error, Metadata, Repository, Status, Tag,
};

const SHA256_PREFIX: &str = "sha256:";
const SHA256_HEX_LEN: usize = 64;

/// Content identity of an extracted workspace note: `sha256:<64 lowercase hex>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ContentIdentity(String);

impl ContentIdentity {
    pub fn parse(value: &str) -> Result<Self, Error> {
        let Some(hex) = value.strip_prefix(SHA256_PREFIX) else {
            return Err(Error::Input(
                "invalid content identity; expected `sha256:<64 lowercase hex>`".into(),
            ));
        };
        if hex.len() != SHA256_HEX_LEN
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::Input(
                "invalid content identity; expected `sha256:<64 lowercase hex>`".into(),
            ));
        }
        Ok(Self(value.to_owned()))
    }

    pub fn from_reader(mut reader: impl std::io::Read) -> std::io::Result<Self> {
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 8192];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let digest = hasher.finalize();
        Ok(Self(format!("{SHA256_PREFIX}{digest:x}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ContentIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ContentIdentity {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Canonical workspace-relative path to an authored prose note (forward-slash
/// separated normal components, never `.meta.yaml`, never escaping the folder).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct NotePath(String);

impl NotePath {
    pub fn parse(value: &str) -> Result<Self, Error> {
        if value.is_empty()
            || value.contains('\\')
            || value.chars().any(char::is_control)
            || Path::new(value).is_absolute()
        {
            return Err(Error::Input(
                "invalid note path; use a relative path inside the workspace".into(),
            ));
        }
        let mut segments = Vec::new();
        for component in Path::new(value).components() {
            match component {
                Component::Normal(part) => {
                    let text = part
                        .to_str()
                        .ok_or_else(|| Error::Input("note path must be valid UTF-8".into()))?;
                    if text.is_empty() {
                        return Err(Error::Input(
                            "invalid note path; use a relative path inside the workspace".into(),
                        ));
                    }
                    segments.push(text);
                }
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(Error::Input(
                        "invalid note path; path may not leave the workspace".into(),
                    ));
                }
            }
        }
        if segments.is_empty() {
            return Err(Error::Input(
                "invalid note path; use a relative path inside the workspace".into(),
            ));
        }
        let normalized = segments.join("/");
        if normalized == METADATA_FILE {
            return Err(Error::Input(
                "cannot record workspace metadata (.meta.yaml) as a note".into(),
            ));
        }
        Ok(Self(normalized))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for NotePath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        let parsed = Self::parse(&raw).map_err(serde::de::Error::custom)?;
        if parsed.0 != raw {
            return Err(serde::de::Error::custom(
                "stored note path is not canonical",
            ));
        }
        Ok(parsed)
    }
}

/// Provenance of a workspace prose extraction entry: either recorded from a
/// confined workspace note with its SHA-256 identity and timestamp, or carried
/// forward from a pre-v2 `promoted` list whose originating note was unrecorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "origin", rename_all = "snake_case")]
pub enum ExtractionOrigin {
    Recorded {
        note: NotePath,
        identity: ContentIdentity,
        handled_at: Timestamp,
    },
    UnknownSource,
}

/// One source-record entry inside a living workspace's `.meta.yaml` envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "SourceRecordWire", try_from = "SourceRecordWire")]
pub enum SourceRecord {
    Extraction {
        origin: ExtractionOrigin,
        produced: Vec<SnippetId>,
    },
    RepositoryRead {
        repo: Repository,
        revision: CommitSha,
        handled_at: Timestamp,
        produced: Vec<SnippetId>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum SourceRecordWire {
    Extraction {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<NotePath>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        identity: Option<ContentIdentity>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handled_at: Option<Timestamp>,
        #[serde(default)]
        produced: Vec<SnippetId>,
    },
    RepositoryRead {
        repo: Repository,
        revision: CommitSha,
        handled_at: Timestamp,
        #[serde(default)]
        produced: Vec<SnippetId>,
    },
}

impl From<SourceRecord> for SourceRecordWire {
    fn from(record: SourceRecord) -> Self {
        match record {
            SourceRecord::Extraction { origin, produced } => match origin {
                ExtractionOrigin::Recorded {
                    note,
                    identity,
                    handled_at,
                } => Self::Extraction {
                    note: Some(note),
                    identity: Some(identity),
                    handled_at: Some(handled_at),
                    produced,
                },
                ExtractionOrigin::UnknownSource => Self::Extraction {
                    note: None,
                    identity: None,
                    handled_at: None,
                    produced,
                },
            },
            SourceRecord::RepositoryRead {
                repo,
                revision,
                handled_at,
                produced,
            } => Self::RepositoryRead {
                repo,
                revision,
                handled_at,
                produced,
            },
        }
    }
}

impl TryFrom<SourceRecordWire> for SourceRecord {
    type Error = Error;
    fn try_from(wire: SourceRecordWire) -> Result<Self, Error> {
        match wire {
            SourceRecordWire::Extraction {
                note,
                identity,
                handled_at,
                produced,
            } => {
                let origin = match (note, identity, handled_at) {
                    (Some(note), Some(identity), Some(handled_at)) => ExtractionOrigin::Recorded {
                        note,
                        identity,
                        handled_at,
                    },
                    (None, None, None) => ExtractionOrigin::UnknownSource,
                    _ => {
                        return Err(Error::Input(
                            "extraction entry must carry note, identity and handled_at together, or omit all three for a carried-forward unknown source"
                                .into(),
                        ));
                    }
                };
                if !ordered(&produced) {
                    return Err(Error::Input(
                        "stored source produced lists must be sorted and deduplicated".into(),
                    ));
                }
                Ok(Self::Extraction { origin, produced })
            }
            SourceRecordWire::RepositoryRead {
                repo,
                revision,
                handled_at,
                produced,
            } => {
                if !ordered(&produced) {
                    return Err(Error::Input(
                        "stored source produced lists must be sorted and deduplicated".into(),
                    ));
                }
                Ok(Self::RepositoryRead {
                    repo,
                    revision,
                    handled_at,
                    produced,
                })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum SourceKey {
    Extraction(ContentIdentity),
    UnknownExtraction,
    RepositoryRead(Repository, CommitSha),
}

impl SourceRecord {
    fn key(&self) -> SourceKey {
        match self {
            Self::Extraction {
                origin: ExtractionOrigin::Recorded { identity, .. },
                ..
            } => SourceKey::Extraction(identity.clone()),
            Self::Extraction {
                origin: ExtractionOrigin::UnknownSource,
                ..
            } => SourceKey::UnknownExtraction,
            Self::RepositoryRead { repo, revision, .. } => {
                SourceKey::RepositoryRead(repo.clone(), revision.clone())
            }
        }
    }

    pub fn produced(&self) -> &[SnippetId] {
        match self {
            Self::Extraction { produced, .. } | Self::RepositoryRead { produced, .. } => produced,
        }
    }

    fn produced_mut(&mut self) -> &mut Vec<SnippetId> {
        match self {
            Self::Extraction { produced, .. } | Self::RepositoryRead { produced, .. } => produced,
        }
    }
}

/// Validates that no two entries in `sources` share the same kind and identity.
pub(super) fn validate_sources(sources: &[SourceRecord]) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    for entry in sources {
        if !ordered(entry.produced()) {
            return Err(Error::Input(
                "stored source produced lists must be sorted and deduplicated".into(),
            ));
        }
        if !seen.insert(entry.key()) {
            return Err(Error::Input(
                "duplicate source record entry for the same identity".into(),
            ));
        }
    }
    Ok(())
}

/// Merges `entry` into `sources`: if an entry of the same kind and identity is
/// already recorded, appends only newly produced snippet IDs without creating a
/// second entry; otherwise appends `entry`.
pub(super) fn merge_source(sources: &mut Vec<SourceRecord>, mut entry: SourceRecord) {
    *entry.produced_mut() = canonical(std::mem::take(entry.produced_mut()));
    let key = entry.key();
    if let Some(existing) = sources.iter_mut().find(|item| item.key() == key) {
        let produced = existing.produced_mut();
        produced.extend(entry.produced().iter().cloned());
        *produced = canonical(std::mem::take(produced));
    } else {
        sources.push(entry);
    }
}

/// Input to `Workspaces::mutate(..., Change::Record(..), ..)`.
#[derive(Debug)]
pub enum Record {
    Note {
        path: String,
        produced: Vec<SnippetId>,
    },
    RepositoryRead {
        repo: String,
        revision: String,
        produced: Vec<SnippetId>,
    },
}

/// Read-time freshness status for an extraction entry, computed lock-free
/// without modifying files or `.meta.yaml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionStatus {
    Unchanged,
    Changed,
    Removed,
    Unknown,
}

impl ExtractionStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Changed => "changed since extraction",
            Self::Removed => "removed",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for ExtractionStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// One source-record entry paired with its read-time extraction status (for
/// extractions; repository reads stay a plain git question).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceStatusEntry {
    Extraction {
        #[serde(flatten)]
        origin: ExtractionOrigin,
        produced: Vec<SnippetId>,
        status: ExtractionStatus,
    },
    RepositoryRead {
        repo: Repository,
        revision: CommitSha,
        handled_at: Timestamp,
        produced: Vec<SnippetId>,
    },
}

impl SourceStatusEntry {
    pub fn produced(&self) -> &[SnippetId] {
        match self {
            Self::Extraction { produced, .. } | Self::RepositoryRead { produced, .. } => produced,
        }
    }

    pub fn status(&self) -> Option<ExtractionStatus> {
        match self {
            Self::Extraction { status, .. } => Some(*status),
            Self::RepositoryRead { .. } => None,
        }
    }
}

/// Confines `note` inside `<home>/workspaces/<workspace_relative>` (refusing
/// escapes and symlinks), confirms it is a regular file, and computes its
/// `sha256:` content identity.
pub(super) fn hash_confined_note(
    home: &Home,
    workspace_relative: &Path,
    note: &NotePath,
) -> Result<ContentIdentity, Error> {
    let relative = Path::new(WORKSPACES_DIR_NAME)
        .join(workspace_relative)
        .join(note.as_str());
    let confined = fsx::confined(home.root(), &relative)?;
    let meta = match fs::symlink_metadata(&confined) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::Input(format!(
                "note `{note}` does not exist in workspace"
            )));
        }
        Err(error) => return Err(Error::io(&confined, error)),
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(Error::Input(format!("note `{note}` is not a regular file")));
    }
    let file = fs::File::open(&confined).map_err(|error| Error::io(&confined, error))?;
    ContentIdentity::from_reader(file).map_err(|error| Error::io(&confined, error))
}

/// Computes read-time statuses for all recorded source entries without taking a
/// lock or mutating files. Symlinked or non-regular recorded notes are reported
/// as diagnostics instead of aborting `show`.
pub(super) fn inspect_sources(
    home: &Home,
    workspace_relative: &Path,
    sources: &[SourceRecord],
) -> (Vec<SourceStatusEntry>, Vec<Diagnostic>) {
    let mut entries = Vec::with_capacity(sources.len());
    let mut diagnostics = Vec::new();
    for record in sources {
        match record {
            SourceRecord::RepositoryRead {
                repo,
                revision,
                handled_at,
                produced,
            } => entries.push(SourceStatusEntry::RepositoryRead {
                repo: repo.clone(),
                revision: revision.clone(),
                handled_at: *handled_at,
                produced: produced.clone(),
            }),
            SourceRecord::Extraction {
                origin: ExtractionOrigin::UnknownSource,
                produced,
            } => entries.push(SourceStatusEntry::Extraction {
                origin: ExtractionOrigin::UnknownSource,
                produced: produced.clone(),
                status: ExtractionStatus::Unknown,
            }),
            SourceRecord::Extraction {
                origin:
                    origin @ ExtractionOrigin::Recorded {
                        note,
                        identity: expected,
                        ..
                    },
                produced,
            } => {
                let relative = Path::new(WORKSPACES_DIR_NAME)
                    .join(workspace_relative)
                    .join(note.as_str());
                let fallback_path = home.root().join(&relative);
                let status = match fsx::confined(home.root(), &relative) {
                    Err(error) => {
                        diagnostics.push(Diagnostic {
                            path: fallback_path,
                            reason: format!(
                                "recorded extraction note `{note}` cannot be inspected safely: {error}"
                            ),
                        });
                        ExtractionStatus::Unknown
                    }
                    Ok(confined) => match fs::symlink_metadata(&confined) {
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            ExtractionStatus::Removed
                        }
                        Err(error) => {
                            diagnostics.push(Diagnostic {
                                path: confined,
                                reason: format!(
                                    "cannot inspect recorded extraction note `{note}`: {error}"
                                ),
                            });
                            ExtractionStatus::Unknown
                        }
                        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
                            diagnostics.push(Diagnostic {
                                path: confined,
                                reason: format!(
                                    "recorded extraction note `{note}` is not a regular file"
                                ),
                            });
                            ExtractionStatus::Unknown
                        }
                        Ok(_) => {
                            match fs::File::open(&confined).and_then(ContentIdentity::from_reader) {
                                Ok(actual) if &actual == expected => ExtractionStatus::Unchanged,
                                Ok(_) => ExtractionStatus::Changed,
                                Err(error) => {
                                    diagnostics.push(Diagnostic {
                                        path: confined,
                                        reason: format!(
                                            "cannot read recorded extraction note `{note}`: {error}"
                                        ),
                                    });
                                    ExtractionStatus::Unknown
                                }
                            }
                        }
                    },
                };
                entries.push(SourceStatusEntry::Extraction {
                    origin: origin.clone(),
                    produced: produced.clone(),
                    status,
                });
            }
        }
    }
    (entries, diagnostics)
}

/// Probes `schema_version` from raw YAML bytes before typed `deny_unknown_fields`
/// deserialization so a v1 envelope carrying `promoted` fails with an explicit
/// version-refusal message naming `instrukt install`.
pub(super) fn probe_schema_version(bytes: &[u8]) -> Option<u32> {
    let value: serde_yaml_ng::Value = serde_yaml_ng::from_slice(bytes).ok()?;
    let mapping = value.as_mapping()?;
    let raw = mapping.get(serde_yaml_ng::Value::String("schema_version".into()))?;
    u32::try_from(raw.as_u64()?).ok()
}

/// Version 1 `.meta.yaml` wire shape, read ONLY by the one-way upgrade-boundary
/// migration (`migrate_v1_envelopes`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireV1 {
    schema_version: u32,
    title: String,
    summary: String,
    status: Status,
    tags: Vec<Tag>,
    #[serde(default)]
    repos: Vec<Repository>,
    revisions: NonZeroU64,
    #[serde(default)]
    promoted: Vec<SnippetId>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl WireV1 {
    fn into_v2(self) -> Result<Metadata, Error> {
        if self.schema_version != 1 {
            return Err(Error::Input(format!(
                "expected schema_version 1 for workspace migration, found {}",
                self.schema_version
            )));
        }
        if !ordered(&self.tags) || !ordered(&self.repos) || !ordered(&self.promoted) {
            return Err(Error::Input(
                "stored sets must be sorted and deduplicated".into(),
            ));
        }
        let sources = if self.promoted.is_empty() {
            Vec::new()
        } else {
            vec![SourceRecord::Extraction {
                origin: ExtractionOrigin::UnknownSource,
                produced: self.promoted,
            }]
        };
        Metadata::from_migrated(MigratedMetadata {
            title: self.title,
            summary: self.summary,
            status: self.status,
            tags: self.tags,
            repos: self.repos,
            revisions: self.revisions,
            sources,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

/// Lock-free scan for workspace `.meta.yaml` envelopes still at
/// `schema_version: 1` across live scopes (`global/*`, `project/*/*`) and
/// retained removals (`.removed/global/*/content`, `.removed/project/*/*/content`,
/// including interrupted `.staging-*` and `.rollback-*` slots). Refuses symlinks.
pub fn pending_v1_envelopes(home: &Home) -> Result<Vec<PathBuf>, Error> {
    let ws_root_rel = PathBuf::from(WORKSPACES_DIR_NAME);
    let ws_root = home.root().join(&ws_root_rel);
    if exists(&ws_root)?.is_none() {
        return Ok(Vec::new());
    }
    fsx::confined(home.root(), &ws_root_rel)?;

    let mut pending = Vec::new();
    // Live global: workspaces/global/<slug>/.meta.yaml
    collect_v1_in_dir(home, &ws_root_rel.join("global"), None, &mut pending)?;
    // Live project: workspaces/project/<project>/<slug>/.meta.yaml
    collect_v1_in_projects(home, &ws_root_rel.join("project"), None, &mut pending)?;
    // Removed global: workspaces/.removed/global/<entry>/content/.meta.yaml
    collect_v1_in_dir(
        home,
        &ws_root_rel.join(".removed/global"),
        Some("content"),
        &mut pending,
    )?;
    // Removed project: workspaces/.removed/project/<project>/<entry>/content/.meta.yaml
    collect_v1_in_projects(
        home,
        &ws_root_rel.join(".removed/project"),
        Some("content"),
        &mut pending,
    )?;

    pending.sort();
    pending.dedup();
    Ok(pending)
}

fn collect_v1_in_projects(
    home: &Home,
    projects_rel: &Path,
    subdir: Option<&str>,
    out: &mut Vec<PathBuf>,
) -> Result<(), Error> {
    let projects_abs = home.root().join(projects_rel);
    if exists(&projects_abs)?.is_none() {
        return Ok(());
    }
    let confined_root = fsx::confined(home.root(), projects_rel)?;
    for project_entry in entries(&confined_root)? {
        let project_rel = projects_rel.join(project_entry.file_name());
        let confined_project = fsx::confined(home.root(), &project_rel)?;
        let Some(meta) = exists(&confined_project)? else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        collect_v1_in_dir(home, &project_rel, subdir, out)?;
    }
    Ok(())
}

fn collect_v1_in_dir(
    home: &Home,
    parent_rel: &Path,
    subdir: Option<&str>,
    out: &mut Vec<PathBuf>,
) -> Result<(), Error> {
    let parent_abs = home.root().join(parent_rel);
    if exists(&parent_abs)?.is_none() {
        return Ok(());
    }
    let confined_parent = fsx::confined(home.root(), parent_rel)?;
    for entry in entries(&confined_parent)? {
        let entry_rel = parent_rel.join(entry.file_name());
        let confined_entry = fsx::confined(home.root(), &entry_rel)?;
        let Some(meta) = exists(&confined_entry)? else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let target_rel = match subdir {
            Some(child) => {
                let child_rel = entry_rel.join(child);
                let child_abs = home.root().join(&child_rel);
                if exists(&child_abs)?.is_none() {
                    continue;
                }
                let confined_child = fsx::confined(home.root(), &child_rel)?;
                if !exists(&confined_child)?.is_some_and(|m| m.is_dir()) {
                    continue;
                }
                child_rel.join(METADATA_FILE)
            }
            None => entry_rel.join(METADATA_FILE),
        };
        let meta_abs = home.root().join(&target_rel);
        if exists(&meta_abs)?.is_none() {
            continue;
        }
        let confined_meta = fsx::confined(home.root(), &target_rel)?;
        let bytes = read_bounded_envelope(&confined_meta)?;
        if probe_schema_version(&bytes) == Some(1) {
            // Return the path anchored at `home.root()` so the upgrade boundary's
            // `strip_prefix(home.root())` maps each file to its exact relative backup slot.
            out.push(meta_abs);
        }
    }
    Ok(())
}

/// Converts every v1 workspace `.meta.yaml` envelope (live and retained) under
/// `home` to v2 atomically under `workspace.lock`, carrying non-empty `promoted`
/// forward as one unknown-source extraction entry. Called only by the upgrade
/// boundary after its pre-migration backup.
pub fn migrate_v1_envelopes(home: &Home) -> Result<Vec<PathBuf>, Error> {
    if !matches!(home.opening(), Opening::Boundary | Opening::Write) {
        return Err(Error::InspectionOnly);
    }
    let lock = fsx::confined(&home.state_dir(), Path::new(WORKSPACE_LOCK_FILE_NAME))?;
    let _guard = fsx::LockGuard::acquire(&lock, LOCK_WAIT)?;
    let pending = pending_v1_envelopes(home)?;
    let mut converted = Vec::with_capacity(pending.len());
    for path in pending {
        let rel = path
            .strip_prefix(home.root())
            .map_err(|error| Error::invalid(&path, error.to_string()))?;
        let confined = fsx::confined(home.root(), rel)?;
        let bytes = read_bounded_envelope(&confined)?;
        let v1: WireV1 = serde_yaml_ng::from_slice(&bytes)
            .map_err(|error| Error::invalid(&confined, error.to_string()))?;
        let v2 = v1.into_v2()?;
        write_yaml(&confined, &v2)?;
        converted.push(path);
    }
    Ok(converted)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use crate::ids::WorkspaceSlug;

    use super::*;
    use crate::workspace::{Change, Init, Scope, Transition, Workspaces};

    fn ts(raw: &str) -> Timestamp {
        raw.parse().expect("valid timestamp")
    }

    fn slug(raw: &str) -> WorkspaceSlug {
        WorkspaceSlug::parse(raw).expect("valid workspace slug")
    }

    fn snippet(raw: &str) -> SnippetId {
        SnippetId::parse(raw).expect("valid snippet id")
    }

    #[test]
    fn record_deduplicates_by_content_identity_and_merges_only_new_snippets() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let scope = Scope::Global;
        let ws = Workspaces::new(&home, &scope);
        let name = slug("alpha");

        ws.mutate(
            &name,
            Change::Init(Init {
                title: Some("Alpha".into()),
                summary: Some("Summary".into()),
                tags: vec![],
                repos: vec![],
            }),
            ts("2030-01-01T00:00:00Z"),
        )
        .unwrap();

        let folder = home.root().join("workspaces/global/alpha");
        fs::write(folder.join("note.md"), b"identical bytes\n").unwrap();
        fs::write(folder.join("renamed.md"), b"identical bytes\n").unwrap();

        ws.mutate(
            &name,
            Change::Record(Record::Note {
                path: "note.md".into(),
                produced: vec![snippet("sdlc/policy/testing")],
            }),
            ts("2030-01-02T00:00:00Z"),
        )
        .unwrap();

        // Same content bytes under a different filename: identity decides sameness,
        // so no second entry is added and only the newly produced snippet is merged.
        let second = ws
            .mutate(
                &name,
                Change::Record(Record::Note {
                    path: "renamed.md".into(),
                    produced: vec![
                        snippet("sdlc/policy/testing"),
                        snippet("sdlc/policy/code-quality"),
                    ],
                }),
                ts("2030-01-03T00:00:00Z"),
            )
            .unwrap();

        let Transition::Recorded(inspection) = second.transition else {
            panic!("expected Recorded transition");
        };
        assert_eq!(inspection.workspace.metadata.sources().len(), 1);
        assert_eq!(
            inspection.workspace.metadata.sources()[0].produced(),
            &[
                snippet("sdlc/policy/code-quality"),
                snippet("sdlc/policy/testing"),
            ]
        );
        assert_eq!(
            inspection.sources[0].status(),
            Some(ExtractionStatus::Unchanged)
        );

        // Removing the original note reports Removed without dropping the entry.
        fs::remove_file(folder.join("note.md")).unwrap();
        let shown = ws.show(&name).unwrap();
        assert_eq!(shown.sources.len(), 1);
        assert_eq!(shown.sources[0].status(), Some(ExtractionStatus::Removed));
    }

    fn init_alpha() -> (tempfile::TempDir, Home, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let ws = Workspaces::new(&home, &Scope::Global);
        ws.mutate(
            &slug("alpha"),
            Change::Init(Init {
                title: Some("Alpha".into()),
                summary: Some("Summary".into()),
                tags: vec![],
                repos: vec![],
            }),
            ts("2030-01-01T00:00:00Z"),
        )
        .unwrap();
        let folder = home.root().join("workspaces/global/alpha");
        (dir, home, folder)
    }

    #[test]
    fn record_refuses_parent_traversal_note_path() {
        let (_dir, home, folder) = init_alpha();
        let before = fs::read(folder.join(METADATA_FILE)).unwrap();
        let err = Workspaces::new(&home, &Scope::Global)
            .mutate(
                &slug("alpha"),
                Change::Record(Record::Note {
                    path: "../secret.md".into(),
                    produced: vec![],
                }),
                ts("2030-01-02T00:00:00Z"),
            )
            .unwrap_err();
        assert!(matches!(err, Error::Input(_)), "unexpected error: {err}");
        assert_eq!(fs::read(folder.join(METADATA_FILE)).unwrap(), before);
    }

    #[test]
    fn record_refuses_absolute_note_path() {
        let (_dir, home, folder) = init_alpha();
        let before = fs::read(folder.join(METADATA_FILE)).unwrap();
        let err = Workspaces::new(&home, &Scope::Global)
            .mutate(
                &slug("alpha"),
                Change::Record(Record::Note {
                    path: "/etc/passwd".into(),
                    produced: vec![],
                }),
                ts("2030-01-02T00:00:00Z"),
            )
            .unwrap_err();
        assert!(matches!(err, Error::Input(_)), "unexpected error: {err}");
        assert_eq!(fs::read(folder.join(METADATA_FILE)).unwrap(), before);
    }

    #[test]
    fn record_refuses_reserved_meta_yaml_note_path() {
        let (_dir, home, folder) = init_alpha();
        let before = fs::read(folder.join(METADATA_FILE)).unwrap();
        let err = Workspaces::new(&home, &Scope::Global)
            .mutate(
                &slug("alpha"),
                Change::Record(Record::Note {
                    path: ".meta.yaml".into(),
                    produced: vec![],
                }),
                ts("2030-01-02T00:00:00Z"),
            )
            .unwrap_err();
        assert!(matches!(err, Error::Input(_)), "unexpected error: {err}");
        assert_eq!(fs::read(folder.join(METADATA_FILE)).unwrap(), before);
    }

    #[test]
    fn record_refuses_symlinked_note() {
        let (dir, home, folder) = init_alpha();
        let outside = dir.path().join("secret.md");
        fs::write(&outside, b"outside").unwrap();
        symlink(&outside, folder.join("link.md")).unwrap();
        let before = fs::read(folder.join(METADATA_FILE)).unwrap();

        let err = Workspaces::new(&home, &Scope::Global)
            .mutate(
                &slug("alpha"),
                Change::Record(Record::Note {
                    path: "link.md".into(),
                    produced: vec![],
                }),
                ts("2030-01-02T00:00:00Z"),
            )
            .unwrap_err();
        assert!(
            matches!(err, Error::Filesystem(_)),
            "unexpected error: {err}"
        );
        assert_eq!(fs::read(folder.join(METADATA_FILE)).unwrap(), before);
    }

    #[test]
    fn record_refuses_missing_note() {
        let (_dir, home, folder) = init_alpha();
        let before = fs::read(folder.join(METADATA_FILE)).unwrap();
        let err = Workspaces::new(&home, &Scope::Global)
            .mutate(
                &slug("alpha"),
                Change::Record(Record::Note {
                    path: "missing.md".into(),
                    produced: vec![],
                }),
                ts("2030-01-02T00:00:00Z"),
            )
            .unwrap_err();
        assert!(matches!(err, Error::Input(_)), "unexpected error: {err}");
        assert_eq!(fs::read(folder.join(METADATA_FILE)).unwrap(), before);
    }

    #[test]
    fn record_refuses_short_repository_revision() {
        let (_dir, home, folder) = init_alpha();
        let before = fs::read(folder.join(METADATA_FILE)).unwrap();
        let err = Workspaces::new(&home, &Scope::Global)
            .mutate(
                &slug("alpha"),
                Change::Record(Record::RepositoryRead {
                    repo: "code.example/team/repo".into(),
                    revision: "abc1234".into(),
                    produced: vec![],
                }),
                ts("2030-01-02T00:00:00Z"),
            )
            .unwrap_err();
        assert!(matches!(err, Error::Input(_)), "unexpected error: {err}");
        assert_eq!(fs::read(folder.join(METADATA_FILE)).unwrap(), before);
    }

    #[test]
    fn record_refuses_non_hex_repository_revision() {
        let (_dir, home, folder) = init_alpha();
        let before = fs::read(folder.join(METADATA_FILE)).unwrap();
        let err = Workspaces::new(&home, &Scope::Global)
            .mutate(
                &slug("alpha"),
                Change::Record(Record::RepositoryRead {
                    repo: "code.example/team/repo".into(),
                    revision: "ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ".into(),
                    produced: vec![],
                }),
                ts("2030-01-02T00:00:00Z"),
            )
            .unwrap_err();
        assert!(matches!(err, Error::Input(_)), "unexpected error: {err}");
        assert_eq!(fs::read(folder.join(METADATA_FILE)).unwrap(), before);
    }

    #[test]
    fn show_reports_diagnostic_when_recorded_note_becomes_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let scope = Scope::Global;
        let ws = Workspaces::new(&home, &scope);
        let name = slug("alpha");

        ws.mutate(
            &name,
            Change::Init(Init {
                title: Some("Alpha".into()),
                summary: Some("Summary".into()),
                tags: vec![],
                repos: vec![],
            }),
            ts("2030-01-01T00:00:00Z"),
        )
        .unwrap();

        let folder = home.root().join("workspaces/global/alpha");
        let note = folder.join("note.md");
        fs::write(&note, b"original").unwrap();
        ws.mutate(
            &name,
            Change::Record(Record::Note {
                path: "note.md".into(),
                produced: vec![snippet("sdlc/policy/testing")],
            }),
            ts("2030-01-02T00:00:00Z"),
        )
        .unwrap();

        let outside = dir.path().join("outside.md");
        fs::write(&outside, b"original").unwrap();
        fs::remove_file(&note).unwrap();
        symlink(&outside, &note).unwrap();

        let inspection = ws.show(&name).unwrap();
        assert_eq!(inspection.sources.len(), 1);
        assert_eq!(
            inspection.sources[0].status(),
            Some(ExtractionStatus::Unknown)
        );
        let canonical_root = fs::canonicalize(dir.path()).unwrap();
        let canonical_str = canonical_root.to_string_lossy();
        let raw_str = dir.path().to_string_lossy();
        let rendered = inspection
            .diagnostics
            .iter()
            .map(|d| {
                format!("{}: {}", d.path.display(), d.reason)
                    .replace(canonical_str.as_ref(), "[TMP]")
                    .replace(raw_str.as_ref(), "[TMP]")
            })
            .collect::<Vec<_>>()
            .join("\n");
        insta::assert_snapshot!("symlinked-recorded-note-diagnostics", rendered);
    }

    #[test]
    fn envelope_256_kib_bound_is_enforced_without_clobbering_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let scope = Scope::Global;
        let ws = Workspaces::new(&home, &scope);
        let name = slug("alpha");

        ws.mutate(
            &name,
            Change::Init(Init {
                title: Some("Alpha".into()),
                summary: Some("Summary".into()),
                tags: vec![],
                repos: vec![],
            }),
            ts("2030-01-01T00:00:00Z"),
        )
        .unwrap();

        let folder = home.root().join("workspaces/global/alpha");
        let meta_path = folder.join(METADATA_FILE);
        let before = fs::read(&meta_path).unwrap();
        let huge_produced: Vec<SnippetId> = (0..10_000)
            .map(|i| snippet(&format!("sdlc/policy/snippet-{i:06}-padding-long-name")))
            .collect();

        let err = ws
            .mutate(
                &name,
                Change::Record(Record::RepositoryRead {
                    repo: "code.example/team/repo".into(),
                    revision: "0123456789abcdef0123456789abcdef01234567".into(),
                    produced: huge_produced,
                }),
                ts("2030-01-02T00:00:00Z"),
            )
            .unwrap_err();
        let canonical_meta = fs::canonicalize(&meta_path).unwrap();
        assert!(
            matches!(err, Error::Invalid { ref path, .. } if path == &canonical_meta),
            "expected Error::Invalid for oversized envelope at {}, got: {err:?}",
            canonical_meta.display()
        );
        assert_eq!(fs::read(&meta_path).unwrap(), before);
    }

    #[test]
    fn v1_envelope_refuses_normal_read_and_migrates_live_and_removed_slots() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let v1_yaml = "\
schema_version: 1
title: Legacy
summary: Carried forward
status: active
tags:
- research
repos:
- code.example/team/repo
revisions: 3
promoted:
- sdlc/policy/testing
created_at: 2029-01-01T00:00:00Z
updated_at: 2029-01-02T00:00:00Z
";
        let live_meta = home.root().join("workspaces/global/legacy/.meta.yaml");
        let removed_meta = home
            .root()
            .join("workspaces/.removed/global/old/content/.meta.yaml");
        let staging_meta = home
            .root()
            .join("workspaces/.removed/project/demo/.staging-abc/content/.meta.yaml");
        let rollback_meta = home
            .root()
            .join("workspaces/.removed/project/demo/.rollback-xyz/content/.meta.yaml");

        for path in [&live_meta, &removed_meta, &staging_meta, &rollback_meta] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, v1_yaml).unwrap();
        }

        // Normal workspace read refuses v1 with typed `Error::OlderSchema`
        // (probing schema_version before `deny_unknown_fields`).
        let canonical_live_meta = fs::canonicalize(&live_meta).unwrap();
        let err = Workspaces::new(&home, &Scope::Global)
            .show(&slug("legacy"))
            .unwrap_err();
        assert!(
            matches!(
                err,
                Error::OlderSchema {
                    ref path,
                    found: 1,
                    current: 2,
                    ..
                } if path == &canonical_live_meta
            ),
            "expected typed Error::OlderSchema(1 -> 2), got: {err:?}"
        );

        let pending = pending_v1_envelopes(&home).unwrap();
        assert_eq!(pending.len(), 4);

        let migrated = migrate_v1_envelopes(&home.opened(Opening::Boundary)).unwrap();
        assert_eq!(migrated.len(), 4);
        assert!(pending_v1_envelopes(&home).unwrap().is_empty());

        let shown = Workspaces::new(&home, &Scope::Global)
            .show(&slug("legacy"))
            .unwrap();
        assert_eq!(shown.workspace.metadata.title(), "Legacy");
        assert_eq!(
            shown.sources,
            vec![SourceStatusEntry::Extraction {
                origin: ExtractionOrigin::UnknownSource,
                produced: vec![snippet("sdlc/policy/testing")],
                status: ExtractionStatus::Unknown,
            }]
        );
        assert_eq!(
            shown.workspace.metadata.sources(),
            &[SourceRecord::Extraction {
                origin: ExtractionOrigin::UnknownSource,
                produced: vec![snippet("sdlc/policy/testing")],
            }]
        );
    }
}
