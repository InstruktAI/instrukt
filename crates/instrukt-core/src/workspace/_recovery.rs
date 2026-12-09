//! Recoverable per-step renames; interrupted content slots remain inspectable.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{fsx, ids::WorkspaceSlug};

use super::_store::{
    Diagnostic, METADATA_FILE, Transition, Workspace, Workspaces, entries, exists, read_metadata,
    read_yaml, require_directory, write_yaml,
};
use super::{Error, Metadata, Scope};

const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const SCHEMA_VERSION: u32 = 1;
const REMOVED: &str = ".removed";
const RECORD: &str = "removal.yaml";
const CONTENT: &str = "content";

#[derive(Debug, Serialize)]
pub struct Removal {
    pub scope: Scope,
    pub slug: WorkspaceSlug,
    pub path: PathBuf,
    pub removed_at: Timestamp,
    pub expires_at: Timestamp,
    pub replaced_previous: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(try_from = "RecordWire")]
struct Record {
    schema_version: u32,
    scope: Scope,
    slug: WorkspaceSlug,
    removed_at: Timestamp,
    expires_at: Timestamp,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordWire {
    schema_version: u32,
    scope: Scope,
    slug: WorkspaceSlug,
    removed_at: Timestamp,
    expires_at: Timestamp,
}

impl Record {
    fn new(scope: Scope, slug: WorkspaceSlug, now: Timestamp) -> Result<Self, Error> {
        let expires_at = now
            .checked_add(RETENTION)
            .map_err(|error| Error::Input(error.to_string()))?;
        Ok(Self {
            schema_version: SCHEMA_VERSION,
            scope,
            slug,
            removed_at: now,
            expires_at,
        })
    }
}
impl TryFrom<RecordWire> for Record {
    type Error = Error;
    fn try_from(wire: RecordWire) -> Result<Self, Error> {
        let expected = Self::new(wire.scope, wire.slug, wire.removed_at)?;
        if wire.schema_version != SCHEMA_VERSION || wire.expires_at != expected.expires_at {
            return Err(Error::Input(
                "unsupported removal schema or invalid recovery deadline".into(),
            ));
        }
        Ok(expected)
    }
}

fn scope_relative(store: &Workspaces<'_>) -> PathBuf {
    Path::new(REMOVED).join(store.scope.relative())
}
fn retained_relative(store: &Workspaces<'_>, slug: &WorkspaceSlug) -> PathBuf {
    scope_relative(store).join(slug.as_str())
}

fn retained(
    store: &Workspaces<'_>,
    slug: &WorkspaceSlug,
    relative: &Path,
) -> Result<(Record, Metadata), Error> {
    let wrapper = store.path(relative)?;
    if exists(&wrapper)?.is_none() {
        return Err(Error::MissingRemoval(wrapper));
    }
    require_directory(&wrapper)?;
    if entries(&wrapper)?
        .iter()
        .any(|entry| entry.file_name() != RECORD && entry.file_name() != CONTENT)
    {
        return Err(Error::invalid(&wrapper, "unrecognized wrapper entries"));
    }
    let record: Record = read_yaml(&store.path(&relative.join(RECORD))?)?;
    if &record.scope != store.scope || &record.slug != slug {
        return Err(Error::invalid(
            &wrapper,
            "removal address does not match this scope and slug",
        ));
    }
    let content = store.path(&relative.join(CONTENT))?;
    require_directory(&content)?;
    let metadata = read_metadata(&store.path(&relative.join(CONTENT).join(METADATA_FILE))?)?;
    Ok((record, metadata))
}

/// Deletes retained content without following links; the record goes last.
fn purge(store: &Workspaces<'_>, relative: &Path) -> Result<(), Error> {
    let content = store.path(&relative.join(CONTENT))?;
    fsx::remove_dir_all(&content).map_err(|error| Error::io(&content, error))?;
    let record = store.path(&relative.join(RECORD))?;
    fsx::remove_file(&record).map_err(|error| Error::io(&record, error))?;
    let wrapper = store.path(relative)?;
    fsx::remove_dir(&wrapper).map_err(|error| Error::io(&wrapper, error))
}

pub(super) fn expire(store: &Workspaces<'_>, now: Timestamp) -> Result<Vec<Diagnostic>, Error> {
    let relative = scope_relative(store);
    let root = store.path(&relative)?;
    let mut diagnostics = Vec::new();
    for entry in entries(&root)? {
        let name = entry.file_name();
        let slug = name
            .to_str()
            .and_then(|name| WorkspaceSlug::parse(name).ok());
        let Some(slug) = slug else {
            diagnostics.push(Diagnostic {
                path: entry.path(),
                reason: "unrecognized retained slot; preserved for manual recovery".into(),
            });
            continue;
        };
        let wrapper = relative.join(slug.as_str());
        match retained(store, &slug, &wrapper) {
            Ok((record, _)) if now >= record.expires_at => purge(store, &wrapper)?,
            Ok(_) => {}
            Err(error) => diagnostics.push(Diagnostic {
                path: entry.path(),
                reason: format!("invalid retained removal preserved: {error}"),
            }),
        }
    }
    Ok(diagnostics)
}

enum SlotKind {
    Staging,
    Rollback,
}

fn slot(store: &Workspaces<'_>, parent_relative: &Path, kind: SlotKind) -> Result<PathBuf, Error> {
    let parent = store.path(parent_relative)?;
    fsx::create_dir_all(&parent).map_err(|error| Error::io(&parent, error))?;
    let prefix = match kind {
        SlotKind::Staging => ".staging-",
        SlotKind::Rollback => ".rollback-",
    };
    let temporary = fsx::temp_dir_in(tempfile::Builder::new().prefix(prefix), &parent)
        .map_err(|error| Error::io(&parent, error))?;
    // No automatic directory guard ever owns a slot after it can receive authored content.
    let kept = temporary.keep();
    let name = kept
        .file_name()
        .ok_or_else(|| Error::invalid(&kept, "slot has no filename"))?
        .to_owned();
    let relative = parent_relative.join(name);
    store.path(&relative)?;
    Ok(relative)
}

struct RemovalPaths {
    live: PathBuf,
    wrapper: PathBuf,
    staging: PathBuf,
    content: PathBuf,
    rollback: Option<PathBuf>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Prepared,
    Displaced,
    ContentMoved,
}

fn move_to_vacant(from: &Path, to: &Path) -> Result<(), Error> {
    if exists(to)?.is_some() {
        return Err(Error::Occupied(to.into()));
    }
    fsx::rename(from, to).map_err(|error| Error::io(from, error))
}

fn rollback(paths: &RemovalPaths, step: Step, cause: Error) -> Error {
    let mut failures = vec![cause.to_string()];
    if step == Step::ContentMoved
        && let Err(error) = move_to_vacant(&paths.content, &paths.live)
    {
        failures.push(format!("returning live content failed: {error}"));
    }
    if step >= Step::Displaced
        && let Some(previous) = &paths.rollback
        && let Err(error) = move_to_vacant(previous, &paths.wrapper)
    {
        failures.push(format!(
            "returning the previous retained wrapper failed: {error}"
        ));
    }
    let mut preserved = Vec::new();
    for path in [&paths.live, &paths.wrapper, &paths.staging]
        .into_iter()
        .chain(paths.rollback.iter())
    {
        match exists(path) {
            Ok(Some(_)) => preserved.push(path.clone()),
            Ok(None) => {}
            Err(error) => {
                preserved.push(path.clone());
                failures.push(format!("recovery-location inspection failed: {error}"));
            }
        }
    }
    Error::Recovery {
        reason: failures.join("; "),
        preserved,
    }
}

pub(super) fn remove(
    store: &Workspaces<'_>,
    slug: &WorkspaceSlug,
    now: Timestamp,
) -> Result<Transition, Error> {
    let live = store.entry(slug)?.path;
    let wrapper_relative = retained_relative(store, slug);
    let wrapper = store.path(&wrapper_relative)?;
    let previous = exists(&wrapper)?.is_some();
    if previous {
        retained(store, slug, &wrapper_relative)?;
    }
    let record = Record::new(store.scope.clone(), slug.clone(), now)?;
    let parent_relative = scope_relative(store);
    let staging_relative = slot(store, &parent_relative, SlotKind::Staging)?;
    let mut paths = RemovalPaths {
        live,
        wrapper,
        staging: store.path(&staging_relative)?,
        content: store.path(&staging_relative.join(CONTENT))?,
        rollback: None,
    };
    if let Err(error) = write_yaml(&store.path(&staging_relative.join(RECORD))?, &record) {
        return Err(rollback(&paths, Step::Prepared, error));
    }
    let rollback_relative = if previous {
        match slot(store, &parent_relative, SlotKind::Rollback) {
            Ok(relative) => {
                paths.rollback = Some(store.path(&relative)?);
                Some(relative)
            }
            Err(error) => return Err(rollback(&paths, Step::Prepared, error)),
        }
    } else {
        None
    };
    let mut step = Step::Prepared;
    if let Some(displaced) = &paths.rollback {
        if let Err(error) =
            fsx::rename(&paths.wrapper, displaced).map_err(|error| Error::io(&paths.wrapper, error))
        {
            return Err(rollback(&paths, step, error));
        }
        step = Step::Displaced;
    }
    if let Err(error) = move_to_vacant(&paths.live, &paths.content) {
        return Err(rollback(&paths, step, error));
    }
    step = Step::ContentMoved;
    if let Err(error) = move_to_vacant(&paths.staging, &paths.wrapper) {
        return Err(rollback(&paths, step, error));
    }
    if let Some(relative) = rollback_relative {
        let cleanup = retained(store, slug, &relative).and_then(|_| purge(store, &relative));
        if let Err(error) = cleanup {
            return Err(Error::Committed {
                operation: "removal",
                path: paths.wrapper.clone(),
                reason: format!("previous removal cleanup failed: {error}"),
                preserved: paths.rollback.into_iter().chain([paths.wrapper]).collect(),
            });
        }
    }
    Ok(Transition::Removed(Removal {
        scope: record.scope,
        slug: record.slug,
        path: paths.wrapper,
        removed_at: record.removed_at,
        expires_at: record.expires_at,
        replaced_previous: previous,
    }))
}

pub(super) fn restore(
    store: &Workspaces<'_>,
    slug: &WorkspaceSlug,
    now: Timestamp,
) -> Result<Transition, Error> {
    let relative = retained_relative(store, slug);
    let wrapper = store.path(&relative)?;
    let (record, metadata) = retained(store, slug, &relative)?;
    if now >= record.expires_at {
        return Err(Error::Expired(wrapper));
    }
    let live = store.live(slug)?;
    if exists(&live)?.is_some() {
        return Err(Error::Occupied(live));
    }
    let content_relative = relative.join(CONTENT);
    let content = store.path(&content_relative)?;
    let workspace = Workspace {
        scope: store.scope.clone(),
        slug: slug.clone(),
        path: content.clone(),
        metadata,
    };
    let mut inspection = store.inspect_at(workspace, &content_relative)?;
    let record_path = store.path(&relative.join(RECORD))?;
    let parent = live
        .parent()
        .ok_or_else(|| Error::invalid(&live, "live address has no parent"))?;
    fsx::create_dir_all(parent).map_err(|error| Error::io(parent, error))?;
    move_to_vacant(&content, &live)?;
    inspection.workspace.path = live.clone();
    let cleanup = fsx::remove_file(&record_path)
        .map_err(|error| Error::io(&record_path, error))
        .and_then(|()| fsx::remove_dir(&wrapper).map_err(|error| Error::io(&wrapper, error)));
    if let Err(error) = cleanup {
        return Err(Error::Committed {
            operation: "restoration",
            path: live.clone(),
            reason: format!("empty wrapper cleanup failed: {error}"),
            preserved: vec![live, wrapper],
        });
    }
    Ok(Transition::Restored(inspection))
}
