//! Scoped living-workspace envelopes over native authored files.

mod _model;
mod _recovery;
mod _sources;
mod _store;

use std::path::PathBuf;

pub use _model::{Init, Metadata, Repository, Scope, Status, StatusFilter, Tag, Update};
pub use _recovery::Removal;
pub use _sources::{
    ContentIdentity, ExtractionOrigin, ExtractionStatus, NotePath, Record, SourceRecord,
    SourceStatusEntry, migrate_v1_envelopes, pending_v1_envelopes,
};
pub use _store::{
    Change, Diagnostic, FileEntry, FileKind, Inspection, Listing, METADATA_FILE, Mutation,
    Transition, Workspace, Workspaces, resolve_scope,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid workspace metadata: {0}")]
    Input(String),
    #[error(
        "workspace envelope at {} uses schema_version {found}, older than this build's {current}; run `instrukt install` to back it up and migrate it",
        path.display()
    )]
    OlderSchema {
        path: PathBuf,
        found: u32,
        current: u32,
        #[source]
        marker: crate::VersionRefusal,
    },
    #[error("workspace is unavailable: {0}")]
    Missing(PathBuf),
    #[error("invalid workspace state at {path}: {reason}; existing files were preserved")]
    Invalid { path: PathBuf, reason: String },
    #[error("cannot access {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Filesystem(#[from] crate::fsx::FsError),
    #[error(transparent)]
    Git(#[from] crate::git::GitError),
    #[error(transparent)]
    Configuration(#[from] crate::config::ConfigError),
    #[error("outside a project, select --global or --project <slug> for the workspace command")]
    ScopeRequired,
    #[error("workspace mutation requires an admitted writing home")]
    InspectionOnly,
    #[error("no retained workspace removal at {0}")]
    MissingRemoval(PathBuf),
    #[error(
        "cannot restore workspace: the live address {0} is occupied; retained content was preserved"
    )]
    Occupied(PathBuf),
    #[error("the workspace recovery window has expired at {0}")]
    Expired(PathBuf),
    #[error("workspace maintenance failed before the requested mutation: {0}")]
    Maintenance(#[source] Box<Error>),
    #[error("workspace removal did not commit: {reason}; recovery locations: {preserved:?}")]
    Recovery {
        reason: String,
        preserved: Vec<PathBuf>,
    },
    #[error(
        "workspace {operation} committed at {path}, but {reason}; preserved locations: {preserved:?}"
    )]
    Committed {
        operation: &'static str,
        path: PathBuf,
        reason: String,
        preserved: Vec<PathBuf>,
    },
}

impl Error {
    fn io(path: &std::path::Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
    fn invalid(path: &std::path::Path, reason: impl Into<String>) -> Self {
        Self::Invalid {
            path: path.to_path_buf(),
            reason: reason.into(),
        }
    }
}
