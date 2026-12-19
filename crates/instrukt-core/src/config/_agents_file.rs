//! The agents file of an instrukt home (`Home::agents_file`) on disk: what
//! the next writing command does to it, its read and the revision of its
//! stored bytes, and every write to it under its one lock — the entry's
//! convergence, and the revision-checked patch that keeps the file to its
//! overrides of the shipped defaults
//! (`project/instrukt/spec/feature/configuration/configuration-editing`,
//! Agents file).
use super::_agents::{Agents, VERSION, canonicalize_retired_driver_role, overrides_only};
use super::_merge::merge_patch;
use super::{_agents::invalid, ConfigError, Revision};
use crate::{fsx::LockGuard, home::Home};
use serde_yaml_ng::{Mapping, Value};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How long a writer of the agents file waits for another.
const LOCK_TIMEOUT: Duration = Duration::from_secs(10);

/// The lock every writer of the agents file holds for its read-modify-write.
pub(super) fn agents_lock(home: &Home) -> PathBuf {
    home.locks_dir().join("agents.lock")
}

/// The revision of the agents file whose stored bytes are `bytes`; `None`,
/// no file, has the absent file's revision, the same on every read.
fn revision_of(bytes: Option<&[u8]>) -> Revision {
    Revision::of(bytes.unwrap_or_default())
}

/// The revision of the agents file's stored bytes; without a file, the
/// absent file's revision, whatever conversion or migration is pending.
/// Nothing is locked or written.
pub fn agents_revision(home: &Home) -> Result<Revision, ConfigError> {
    Ok(revision_of(read_existing(&home.agents_file())?.as_deref()))
}

/// The value at dotted `path` of the effective agent selection
/// ([`agents_document`]), or the whole selection without a path, literally:
/// nothing is interpolated. A path that does not exist fails, naming the
/// missing segment. Nothing is locked or written.
pub fn agents_value(home: &Home, path: Option<&str>) -> Result<Value, ConfigError> {
    let document = agents_document(home)?;
    let Some(path) = path else {
        return Ok(document);
    };
    let segments: Vec<&str> = path.split('.').collect();
    let (_, value) = super::_interpolate::at_path(&document, &segments, path)?;
    Ok(value.clone())
}

/// The effective agent selection as every reading command sees the file,
/// merged over the shipped defaults, validated, as literal data. Nothing is
/// locked or written.
fn agents_document(home: &Home) -> Result<Value, ConfigError> {
    let stored = read_existing(&home.agents_file())?;
    let text = Agents::selection_text(stored)?;
    let document = Agents::effective_document(&text)?;
    Agents::validated(document.clone())?;
    Ok(document)
}

/// Applies merge `patch` to the agents file's overrides, only while its
/// stored bytes still have revision `expected` and the resulting effective
/// selection is valid, and stores only what differs from the shipped
/// defaults: the file is written atomically, or removed when no override
/// remains. Returns the new revision. A patch that changes the file makes
/// every other patch from `expected` stale; one that leaves the stored bytes
/// as they were (such as an empty patch on an absent file) leaves `expected`
/// current.
///
/// As a layer patch does with the machine's layer, the patch first persists,
/// under the same lock, what the next writing command does to the file — its
/// recognised-copy removal — and keeps that when it refuses.
pub fn patch_agents(
    home: &Home,
    expected: &Revision,
    patch: &Value,
) -> Result<Revision, ConfigError> {
    if !patch.is_mapping() {
        return Err(ConfigError::PatchNotAMapping);
    }
    let started = Instant::now();
    let _agents = LockGuard::acquire(&agents_lock(home), LOCK_TIMEOUT)?;
    let path = home.agents_file();
    let before = read_existing(&path)?;
    if let Some(bytes) = before.as_deref() {
        require_current(&path, bytes)?;
    }
    let inspected = revision_of(before.as_deref());
    if &inspected != expected {
        return Err(ConfigError::RevisionMismatch {
            expected: expected.to_string(),
            current: inspected.to_string(),
        });
    }
    let (revision, removed) = match stored_overrides(before.as_deref(), patch, &path)? {
        None => {
            match crate::fsx::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(crate::fsx::FsError::Write { path, source }.into());
                }
            }
            (revision_of(None), true)
        }
        Some(reduced) => (
            super::_layer::write(&path, before.as_deref().unwrap_or_default(), &reduced)?,
            false,
        ),
    };
    tracing::debug!(
        event = "agents_patched",
        from_revision = %expected,
        revision = %revision,
        removed,
        duration_ms = super::_layer::elapsed_ms(started),
    );
    Ok(revision)
}

/// Applies `patch` to `before` (or a fresh `{schema_version: VERSION}` document
/// when absent), validates the resulting effective selection, and reduces to
/// overrides only; returns `None` when nothing beyond `schema_version` remains.
fn stored_overrides(
    before: Option<&[u8]>,
    patch: &Value,
    path: &Path,
) -> Result<Option<Value>, ConfigError> {
    let mut overrides = match before {
        Some(bytes) => {
            let parsed: Value =
                serde_yaml_ng::from_slice(bytes).map_err(|source| ConfigError::Parse {
                    path: path.to_path_buf(),
                    source,
                })?;
            match parsed {
                Value::Null => Value::Mapping(Mapping::new()),
                Value::Mapping(_) => parsed,
                _ => {
                    return Err(ConfigError::NotAMapping {
                        path: path.to_path_buf(),
                    });
                }
            }
        }
        None => {
            let mut doc = Mapping::new();
            doc.insert("schema_version".into(), VERSION.into());
            Value::Mapping(doc)
        }
    };
    canonicalize_retired_driver_role(&mut overrides)?;
    merge_patch(&mut overrides, patch);
    let text = super::render_yaml(&overrides).map_err(|source| ConfigError::Render {
        path: path.to_path_buf(),
        source,
    })?;
    let _: Agents = Agents::parse(&text)?;
    let reduced = overrides_only(overrides)?;
    let empty = reduced
        .as_mapping()
        .is_some_and(|fields| fields.keys().all(|k| k.as_str() == Some("schema_version")));
    Ok((!empty).then_some(reduced))
}

fn version(path: &Path, file: &[u8]) -> Result<u64, ConfigError> {
    let doc: Value = serde_yaml_ng::from_slice(file).map_err(|e| invalid(e.to_string()))?;
    let found = doc
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| ConfigError::UnknownSchema {
            path: path.to_owned(),
        })?;
    match found {
        VERSION => Ok(found),
        n if n > VERSION => Err(ConfigError::NewerSchema {
            path: path.to_owned(),
            found,
            current: VERSION,
        }),
        _ => Err(ConfigError::UnsupportedSchema {
            path: path.to_owned(),
            found,
            baseline: VERSION,
        }),
    }
}

fn require_current(path: &Path, file: &[u8]) -> Result<(), ConfigError> {
    let _ = version(path, file)?;
    Agents::from_documents(Some(file.to_owned())).map(|_| ())
}

impl Agents {
    /// Check the machine document even when the command never selects a model.
    pub fn check_current(home: &Home) -> Result<(), ConfigError> {
        let path = home.agents_file();
        if let Some(bytes) = read_existing(&path)? {
            require_current(&path, &bytes)?;
        }
        Ok(())
    }

    pub(super) fn read_file(home: &Home) -> Result<Self, ConfigError> {
        let path = home.agents_file();
        let existing = read_existing(&path)?;
        if let Some(bytes) = &existing {
            let _ = version(&path, bytes)?;
        }
        Self::from_documents(existing)
    }

    /// Validates that any present `agents.yaml` is at the current schema
    /// before a writing command proceeds.
    pub fn converge_file(home: &Home) -> Result<(), ConfigError> {
        Self::check_current(home)
    }

    /// What a reading command reports about `agents.yaml`: validates its
    /// schema version without modifying disk.
    pub fn inspection_notice(home: &Home) -> Result<Option<String>, ConfigError> {
        let path = home.agents_file();
        let Some(bytes) = read_existing(&path)? else {
            return Ok(None);
        };
        let _ = version(&path, &bytes)?;
        Ok(None)
    }
}

/// `agents.yaml`'s bytes, or `None` when there is no file.
pub(super) fn read_existing(path: &Path) -> Result<Option<Vec<u8>>, ConfigError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ConfigError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{_agents::VERSION, SHIPPED_AGENTS};
    use serde_yaml_ng::Value;
    use std::path::Path;

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn a_patch_removing_the_last_override_leaves_nothing_to_store() {
        let before = format!(
            "schema_version: {VERSION}\nroles: {{planner: {{candidates: [{{profile: codex, model: custom}}]}}}}\n"
        );
        let patch = yaml("roles: {planner: {candidates: ~}}");
        let stored =
            super::stored_overrides(Some(before.as_bytes()), &patch, Path::new("agents.yaml"))
                .unwrap();
        assert_eq!(stored, None);
    }

    #[test]
    fn a_patch_on_no_file_stores_only_what_differs_from_the_shipped_defaults() {
        let shipped = yaml(SHIPPED_AGENTS);
        let builder = &shipped["roles"]["builder"];
        let mut reversed = builder["candidates"].as_sequence().unwrap().clone();
        reversed.reverse();
        let mut patch = yaml("roles: {builder: {}}");
        patch["roles"]["builder"]["class"] = builder["class"].clone();
        patch["roles"]["builder"]["candidates"] = Value::Sequence(reversed.clone());
        let mut expected = yaml(&format!(
            "schema_version: {VERSION}\nroles: {{builder: {{}}}}"
        ));
        expected["roles"]["builder"]["candidates"] = Value::Sequence(reversed);
        let stored = super::stored_overrides(None, &patch, Path::new("agents.yaml")).unwrap();
        assert_eq!(stored, Some(expected));
    }

    fn temp_home() -> (tempfile::TempDir, crate::home::Home) {
        let dir = tempfile::tempdir().unwrap();
        let home = crate::home::Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root()).unwrap();
        (dir, home)
    }

    #[test]
    fn patching_from_a_stale_revision_is_refused_and_leaves_the_file_unchanged() {
        let (_dir, home) = temp_home();
        let absent = super::agents_revision(&home).unwrap();
        let current = super::patch_agents(
            &home,
            &absent,
            &yaml("roles: {builder: {candidates: [{profile: codex, model: custom}]}}"),
        )
        .unwrap();
        let stored = std::fs::read(home.agents_file()).unwrap();

        let refused = super::patch_agents(
            &home,
            &absent,
            &yaml("roles: {builder: {candidates: [{profile: codex, model: other}]}}"),
        );
        assert!(
            matches!(
                &refused,
                Err(super::ConfigError::RevisionMismatch { expected, current: found })
                    if expected == absent.as_str() && found == current.as_str()
            ),
            "{refused:?}"
        );
        assert_eq!(std::fs::read(home.agents_file()).unwrap(), stored);
    }

    #[test]
    fn patching_with_an_invalid_profile_is_refused_and_writes_no_file() {
        let (_dir, home) = temp_home();
        let absent = super::agents_revision(&home).unwrap();
        let refused = super::patch_agents(
            &home,
            &absent,
            &yaml("roles: {builder: {candidates: [{profile: missing, model: custom}]}}"),
        );
        assert!(
            matches!(refused, Err(super::ConfigError::InvalidValue { .. })),
            "{refused:?}"
        );
        assert!(!home.agents_file().exists());
        assert_eq!(super::agents_revision(&home).unwrap(), absent);
    }

    #[test]
    fn agents_value_reads_dotted_paths_literally_without_interpolating_references() {
        let (_dir, home) = temp_home();
        let rev = super::agents_revision(&home).unwrap();
        super::patch_agents(
            &home,
            &rev,
            &yaml(
                "default: {candidates: [{profile: codex, model: 'gpt-{project}', effort: high}]}",
            ),
        )
        .unwrap();

        assert_eq!(
            super::agents_value(&home, Some("default.candidates.0.model")).unwrap(),
            Value::String("gpt-{project}".into())
        );
    }

    #[test]
    fn agents_value_refuses_a_missing_dotted_path_naming_the_missing_segment() {
        let (_dir, home) = temp_home();
        assert!(matches!(
            super::agents_value(&home, Some("roles.missing")),
            Err(super::ConfigError::MissingKey { segment, .. }) if segment == "missing"
        ));
    }
}
