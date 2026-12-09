use std::{
    collections::BTreeMap,
    fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    time::Duration,
};

use jiff::Timestamp;
use serde::{Serialize, de::DeserializeOwned};

use crate::{
    fsx,
    home::{Home, WORKSPACE_LOCK_FILE_NAME, WORKSPACES_DIR_NAME},
    ids::{CommitSha, WorkspaceSlug},
};

use super::{
    _model::SCHEMA_VERSION,
    _sources::{hash_confined_note, inspect_sources, probe_schema_version},
    Error, ExtractionOrigin, Init, Metadata, NotePath, Record, Repository, Scope, SourceRecord,
    SourceStatusEntry, StatusFilter, Tag, Update,
};

pub const METADATA_FILE: &str = ".meta.yaml";
const ENTRY_FILE: &str = "index.md";
pub(super) const ENVELOPE_BYTES: usize = 256 * 1024;
pub(super) const LOCK_WAIT: Duration = Duration::from_secs(10);

pub fn resolve_scope(cwd: &Path, explicit: Option<Scope>) -> Result<Scope, Error> {
    if let Some(scope) = explicit {
        return Ok(scope);
    }
    let project = crate::git::worktree_root(cwd)?
        .map(|root| crate::config::project_slug(&root))
        .transpose()?
        .flatten();
    project.map(Scope::Project).ok_or(Error::ScopeRequired)
}

#[derive(Debug, Serialize)]
pub struct Workspace {
    pub scope: Scope,
    pub slug: WorkspaceSlug,
    pub path: PathBuf,
    pub metadata: Metadata,
}

#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    File,
    Directory,
    UnsafeLink,
    Other,
}

#[derive(Debug, Serialize)]
pub struct FileEntry {
    pub path: PathBuf,
    pub kind: FileKind,
}

#[derive(Debug, Serialize)]
pub struct Inspection {
    pub workspace: Workspace,
    pub files: Vec<FileEntry>,
    pub sources: Vec<SourceStatusEntry>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Serialize)]
pub struct Listing {
    pub scope: Scope,
    pub tag_cloud: BTreeMap<Tag, usize>,
    pub workspaces: Vec<Workspace>,
    pub diagnostics: Vec<Diagnostic>,
}

pub enum Change {
    Init(Init),
    Update(Update),
    Record(Record),
    Remove,
    Restore,
}
#[derive(Debug)]
pub enum Transition {
    Created(Inspection),
    Joined(Inspection),
    Updated(Inspection),
    Recorded(Inspection),
    Removed(super::Removal),
    Restored(Inspection),
}
#[derive(Debug)]
pub struct Mutation {
    pub transition: Transition,
    pub diagnostics: Vec<Diagnostic>,
}

/// Owns complete envelope operations within exactly one resolved scope.
pub struct Workspaces<'a> {
    pub(super) home: &'a Home,
    pub(super) scope: &'a Scope,
}

impl<'a> Workspaces<'a> {
    pub fn new(home: &'a Home, scope: &'a Scope) -> Self {
        Self { home, scope }
    }

    pub(super) fn path(&self, relative: &Path) -> Result<PathBuf, Error> {
        Ok(fsx::confined(
            self.home.root(),
            &Path::new(WORKSPACES_DIR_NAME).join(relative),
        )?)
    }
    pub(super) fn live_relative(&self, slug: &WorkspaceSlug) -> PathBuf {
        self.scope.relative().join(slug.as_str())
    }
    pub(super) fn live(&self, slug: &WorkspaceSlug) -> Result<PathBuf, Error> {
        self.path(&self.live_relative(slug))
    }

    pub(super) fn entry(&self, slug: &WorkspaceSlug) -> Result<Workspace, Error> {
        let path = self.live(slug)?;
        require_directory(&path)?;
        let file = self.path(&self.live_relative(slug).join(METADATA_FILE))?;
        let metadata = match read_metadata(&file) {
            Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                if exists(&path)?.is_none() {
                    return Err(Error::Missing(path));
                }
                return Err(Error::invalid(
                    &path,
                    "unregistered directory: .meta.yaml is missing",
                ));
            }
            other => other?,
        };
        Ok(Workspace {
            scope: self.scope.clone(),
            slug: slug.clone(),
            path,
            metadata,
        })
    }

    pub fn show(&self, slug: &WorkspaceSlug) -> Result<Inspection, Error> {
        let workspace = self.entry(slug)?;
        self.inspect_at(workspace, &self.live_relative(slug))
    }

    pub(super) fn inspect_at(
        &self,
        workspace: Workspace,
        root_relative: &Path,
    ) -> Result<Inspection, Error> {
        let mut files = Vec::new();
        let mut diagnostics = Vec::new();
        for entry in walkdir::WalkDir::new(&workspace.path)
            .follow_links(false)
            .min_depth(1)
            .sort_by_file_name()
        {
            let entry = entry.map_err(|error| {
                Error::invalid(
                    &workspace.path,
                    format!("file listing unavailable: {error}"),
                )
            })?;
            let relative = entry
                .path()
                .strip_prefix(&workspace.path)
                .map_err(|error| Error::invalid(entry.path(), error.to_string()))?
                .to_path_buf();
            let kind = if entry.file_type().is_symlink() {
                diagnostics.push(Diagnostic {
                    path: entry.path().into(),
                    reason: "symbolic link was not followed".into(),
                });
                FileKind::UnsafeLink
            } else {
                self.path(&root_relative.join(&relative))?;
                if entry.file_type().is_dir() {
                    FileKind::Directory
                } else if entry.file_type().is_file() {
                    FileKind::File
                } else {
                    FileKind::Other
                }
            };
            files.push(FileEntry {
                path: relative,
                kind,
            });
        }
        let (sources, source_diagnostics) =
            inspect_sources(self.home, root_relative, workspace.metadata.sources());
        diagnostics.extend(source_diagnostics);
        Ok(Inspection {
            workspace,
            files,
            sources,
            diagnostics,
        })
    }

    pub fn list(
        &self,
        status: StatusFilter,
        tag: Option<&Tag>,
        repo: Option<&Repository>,
    ) -> Result<Listing, Error> {
        let path = self.path(&self.scope.relative())?;
        let mut listing = Listing {
            scope: self.scope.clone(),
            tag_cloud: BTreeMap::new(),
            workspaces: Vec::new(),
            diagnostics: Vec::new(),
        };
        for entry in entries(&path)? {
            let name = entry.file_name();
            let result = name
                .to_str()
                .ok_or_else(|| Error::invalid(&entry.path(), "workspace name is not UTF-8"))
                .and_then(|name| {
                    WorkspaceSlug::parse(name)
                        .map_err(|error| Error::invalid(&entry.path(), error.to_string()))
                })
                .and_then(|slug| self.entry(&slug));
            match result {
                Ok(workspace) => {
                    for tag in workspace.metadata.tags() {
                        *listing.tag_cloud.entry(tag.clone()).or_default() += 1;
                    }
                    if matches!(status, StatusFilter::Only(wanted) if workspace.metadata.status() != wanted)
                        || tag.is_some_and(|tag| !workspace.metadata.tags().contains(tag))
                        || repo.is_some_and(|repo| !workspace.metadata.repos().contains(repo))
                    {
                        continue;
                    }
                    listing.workspaces.push(workspace);
                }
                Err(error) => listing.diagnostics.push(Diagnostic {
                    path: entry.path(),
                    reason: error.to_string(),
                }),
            }
        }
        Ok(listing)
    }

    pub fn mutate(
        &self,
        slug: &WorkspaceSlug,
        change: Change,
        now: Timestamp,
    ) -> Result<Mutation, Error> {
        if self.home.opening() != crate::home::Opening::Write {
            return Err(Error::InspectionOnly);
        }
        let lock = fsx::confined(&self.home.state_dir(), Path::new(WORKSPACE_LOCK_FILE_NAME))?;
        let _guard = fsx::LockGuard::acquire(&lock, LOCK_WAIT)?;
        let diagnostics = super::_recovery::expire(self, now)
            .map_err(|error| Error::Maintenance(Box::new(error)))?;
        let transition = match change {
            Change::Init(input) => self.init(slug, input, now)?,
            Change::Update(input) => self.update(slug, input, now)?,
            Change::Record(input) => self.record(slug, input, now)?,
            Change::Remove => super::_recovery::remove(self, slug, now)?,
            Change::Restore => super::_recovery::restore(self, slug, now)?,
        };
        Ok(Mutation {
            transition,
            diagnostics,
        })
    }

    fn init(&self, slug: &WorkspaceSlug, input: Init, now: Timestamp) -> Result<Transition, Error> {
        let path = self.live(slug)?;
        if exists(&path)?.is_some() {
            return self.show(slug).map(Transition::Joined);
        }
        let metadata = Metadata::create(input, now)?;
        let file = self.path(&self.live_relative(slug).join(METADATA_FILE))?;
        let encoded = encode_yaml(&file, &metadata)?;
        let starter = self.path(&self.live_relative(slug).join(ENTRY_FILE))?;
        fsx::create_dir_all(&path).map_err(|error| Error::io(&path, error))?;
        if exists(&starter)?.is_some() {
            require_file(&starter)?;
        } else {
            let mut temporary =
                fsx::temp_file_in(&path).map_err(|error| Error::io(&starter, error))?;
            temporary
                .write_all(
                    format!(
                        "# {}\n\n{}\n\n## Files\n\n- {ENTRY_FILE} — living entry point and file map.\n",
                        metadata.title(),
                        metadata.summary()
                    )
                    .as_bytes(),
                )
                .map_err(|error| Error::io(&starter, error))?;
            temporary
                .as_file()
                .sync_all()
                .map_err(|error| Error::io(&starter, error))?;
            match fsx::persist_noclobber(temporary, &starter) {
                Ok(_) => {}
                // A native author creating the entry concurrently keeps their bytes.
                Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    self.path(&self.live_relative(slug).join(ENTRY_FILE))?;
                    require_file(&starter)?;
                }
                Err(error) => return Err(Error::io(&starter, error.error)),
            }
        }
        fsx::atomic_write(&file, encoded.as_bytes())?;
        self.show(slug)
            .map(Transition::Created)
            .map_err(|error| Error::Committed {
                operation: "initialization",
                path: path.clone(),
                reason: format!("inspection failed: {error}"),
                preserved: vec![path],
            })
    }

    fn update(
        &self,
        slug: &WorkspaceSlug,
        input: Update,
        now: Timestamp,
    ) -> Result<Transition, Error> {
        let mut inspection = self.show(slug)?;
        let metadata = inspection.workspace.metadata.update(input, now)?;
        let file = self.path(&self.live_relative(slug).join(METADATA_FILE))?;
        write_yaml(&file, &metadata)?;
        inspection.workspace.metadata = metadata;
        Ok(Transition::Updated(inspection))
    }

    fn record(
        &self,
        slug: &WorkspaceSlug,
        input: Record,
        now: Timestamp,
    ) -> Result<Transition, Error> {
        let workspace = self.entry(slug)?;
        let entry = match input {
            Record::Note { path, produced } => {
                let note = NotePath::parse(&path)?;
                let identity = hash_confined_note(self.home, &self.live_relative(slug), &note)?;
                SourceRecord::Extraction {
                    origin: ExtractionOrigin::Recorded {
                        note,
                        identity,
                        handled_at: now,
                    },
                    produced,
                }
            }
            Record::RepositoryRead {
                repo,
                revision,
                produced,
            } => {
                let repo = Repository::parse(&repo)?;
                let revision =
                    CommitSha::parse(&revision).map_err(|error| Error::Input(error.to_string()))?;
                SourceRecord::RepositoryRead {
                    repo,
                    revision,
                    handled_at: now,
                    produced,
                }
            }
        };
        let metadata = workspace.metadata.record_source(entry, now)?;
        let file = self.path(&self.live_relative(slug).join(METADATA_FILE))?;
        write_yaml(&file, &metadata)?;
        let updated = Workspace {
            metadata,
            ..workspace
        };
        let inspection = self.inspect_at(updated, &self.live_relative(slug))?;
        Ok(Transition::Recorded(inspection))
    }
}

pub(super) fn exists(path: &Path) -> Result<Option<fs::Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::io(path, error)),
    }
}
pub(super) fn require_directory(path: &Path) -> Result<(), Error> {
    match exists(path)? {
        Some(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
        Some(_) => Err(Error::invalid(
            path,
            "expected a directory, not a link or file",
        )),
        None => Err(Error::Missing(path.into())),
    }
}
pub(super) fn entries(path: &Path) -> Result<Vec<fs::DirEntry>, Error> {
    if exists(path)?.is_none() {
        return Ok(Vec::new());
    }
    let mut entries = fs::read_dir(path)
        .map_err(|error| Error::io(path, error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| Error::io(path, error))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    Ok(entries)
}
pub(super) fn read_metadata(path: &Path) -> Result<Metadata, Error> {
    require_file(path)?;
    let file = fs::File::open(path).map_err(|error| Error::io(path, error))?;
    let mut bytes = Vec::new();
    file.take((ENVELOPE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::io(path, error))?;
    if bytes.len() > ENVELOPE_BYTES {
        return Err(Error::invalid(path, "envelope exceeds the 256 KiB limit"));
    }
    // Probe schema_version before typed `deny_unknown_fields` deserialization so
    // a v1 envelope (even one carrying `promoted`) fails cleanly naming `instrukt install`.
    if let Some(found) = probe_schema_version(&bytes)
        && found < SCHEMA_VERSION
    {
        return Err(Error::OlderSchema {
            path: path.to_path_buf(),
            found,
            current: SCHEMA_VERSION,
            marker: crate::VersionRefusal,
        });
    }
    let value: Metadata = serde_yaml_ng::from_slice(&bytes)
        .map_err(|error| Error::invalid(path, error.to_string()))?;
    encode_yaml(path, &value)?;
    Ok(value)
}

pub(super) fn read_yaml<T: DeserializeOwned + Serialize>(path: &Path) -> Result<T, Error> {
    require_file(path)?;
    let file = fs::File::open(path).map_err(|error| Error::io(path, error))?;
    let mut bytes = Vec::new();
    file.take((ENVELOPE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::io(path, error))?;
    if bytes.len() > ENVELOPE_BYTES {
        return Err(Error::invalid(path, "envelope exceeds the 256 KiB limit"));
    }
    let value = serde_yaml_ng::from_slice(&bytes)
        .map_err(|error| Error::invalid(path, error.to_string()))?;
    encode_yaml(path, &value)?;
    Ok(value)
}

pub(super) fn require_file(path: &Path) -> Result<(), Error> {
    let metadata = fs::symlink_metadata(path).map_err(|error| Error::io(path, error))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(Error::invalid(path, "expected a regular file"));
    }
    Ok(())
}
fn encode_yaml<T: Serialize>(path: &Path, value: &T) -> Result<String, Error> {
    let text =
        serde_yaml_ng::to_string(value).map_err(|error| Error::invalid(path, error.to_string()))?;
    if text.len() > ENVELOPE_BYTES {
        return Err(Error::invalid(path, "envelope exceeds the 256 KiB limit"));
    }
    Ok(text)
}
pub(super) fn write_yaml<T: Serialize>(path: &Path, value: &T) -> Result<(), Error> {
    Ok(fsx::atomic_write(
        path,
        encode_yaml(path, value)?.as_bytes(),
    )?)
}
