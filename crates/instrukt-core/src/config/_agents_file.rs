//! The agents file of an instrukt home (`Home::agents_file`) on disk: what
//! the next writing command does to it, its read and the revision of its
//! stored bytes, and every write to it under its one lock — the entry's
//! convergence, and the revision-checked patch that keeps the file to its
//! overrides of the shipped defaults
//! (`project/instrukt/spec/feature/configuration/configuration-editing`,
//! Agents file).
use super::_agents::{Agents, VERSION, overrides_only};
use super::_merge::merge_patch;
use super::{_agents::invalid, _agents_v4, ConfigError, Revision};
use crate::{fsx::LockGuard, home::Home};
use serde::Deserialize;
use serde_yaml_ng::{Mapping, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const DEPLOYMENT_VERSION: u64 = 1;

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
    let agents = LockGuard::acquire(&agents_lock(home), LOCK_TIMEOUT)?;
    let path = home.agents_file();
    let inspected = revision_of(read_existing(&path)?.as_deref());
    converge_holding(home, &agents)?;
    let before = read_existing(&path)?;
    if &inspected != expected {
        return Err(ConfigError::RevisionMismatch {
            expected: expected.to_string(),
            current: revision_of(before.as_deref()).to_string(),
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

fn converge_holding(home: &Home, _agents: &LockGuard) -> Result<(), ConfigError> {
    let path = home.agents_file();
    let state = home.agents_deployment_file();
    let Some(current) = read_existing(&path)? else {
        return Ok(());
    };
    require_current(&path, &current)?;
    match next_write(&current, Deployment::load(&state).as_ref()) {
        NextWrite::Keep => {}
        NextWrite::Remove => remove_copy(&path, &state)?,
    }
    Ok(())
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
        VERSION | _agents_v4::VERSION => Ok(found),
        n if n > VERSION => Err(ConfigError::NewerSchema {
            path: path.to_owned(),
            found,
            current: VERSION,
        }),
        _ => Err(ConfigError::UnsupportedSchema {
            path: path.to_owned(),
            found,
            baseline: _agents_v4::VERSION,
        }),
    }
}

fn require_current(path: &Path, file: &[u8]) -> Result<(), ConfigError> {
    let found = version(path, file)?;
    if found != VERSION {
        return Err(ConfigError::OlderSchema {
            path: path.to_owned(),
            found,
            current: VERSION,
            door: super::_layer::UPGRADE_DOOR.into(),
        });
    }
    Agents::from_documents(Some(file.to_owned())).map(|_| ())
}

fn converted(home: &Home, bytes: &[u8]) -> Result<Option<Value>, ConfigError> {
    if next_write(
        bytes,
        Deployment::load(&home.agents_deployment_file()).as_ref(),
    ) == NextWrite::Remove
    {
        return Ok(None);
    }
    let file = serde_yaml_ng::from_slice(bytes).map_err(|e| invalid(e.to_string()))?;
    let overrides = _agents_v4::convert(file)?;
    Ok((overrides
        .as_mapping()
        .is_some_and(|fields| fields.len() > 1))
    .then_some(overrides))
}

pub(super) fn pending(home: &Home) -> Result<Option<Revision>, ConfigError> {
    let path = home.agents_file();
    let Some(bytes) = read_existing(&path)? else {
        return Ok(None);
    };
    if version(&path, &bytes)? == VERSION {
        require_current(&path, &bytes)?;
        return Ok(None);
    }
    converted(home, &bytes)?;
    Ok(Some(Revision::of(&bytes)))
}

pub(super) fn upgrade(home: &Home, expected: &Revision) -> Result<(), ConfigError> {
    let _guard = LockGuard::acquire(&agents_lock(home), LOCK_TIMEOUT)?;
    let path = home.agents_file();
    let current = read_existing(&path)?;
    let revision = revision_of(current.as_deref());
    if revision != *expected {
        return Err(ConfigError::RevisionMismatch {
            expected: expected.to_string(),
            current: revision.to_string(),
        });
    }
    let bytes = current.ok_or_else(|| invalid("missing agents document"))?;
    if version(&path, &bytes)? != _agents_v4::VERSION {
        return Err(invalid("agents version changed during upgrade"));
    }
    match converted(home, &bytes)? {
        Some(value) => {
            super::_layer::write(&path, &bytes, &value)?;
        }
        None => remove_copy(&path, &home.agents_deployment_file())?,
    }
    Ok(())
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
        let existing = read_existing(&home.agents_file())?;
        if let Some(bytes) = &existing
            && version(&home.agents_file(), bytes)? == _agents_v4::VERSION
        {
            if home.opening().older_documents() == crate::home::OlderDocuments::Refuse {
                require_current(&home.agents_file(), bytes)?;
            }
            return match converted(home, bytes)? {
                Some(overrides) => Self::parse(
                    &serde_yaml_ng::to_string(&overrides).map_err(|e| invalid(e.to_string()))?,
                ),
                None => Self::from_documents(None),
            };
        }
        Self::from_documents(existing)
    }

    /// What a writing command does to `agents.yaml` before reading it. A full
    /// copy of shipped defaults the deployment record recognises as unedited
    /// is removed, and then the record; any other file is kept.
    pub fn converge_file(home: &Home) -> Result<(), ConfigError> {
        let path = home.agents_file();
        let state = home.agents_deployment_file();
        let Some(before) = read_existing(&path)? else {
            return Ok(());
        };
        require_current(&path, &before)?;
        if next_write(&before, Deployment::load(&state).as_ref()) == NextWrite::Keep {
            return Ok(());
        }
        let lock = LockGuard::acquire(&agents_lock(home), LOCK_TIMEOUT)?;
        converge_holding(home, &lock)
    }

    /// What a reading command reports about `agents.yaml`: the change the
    /// next writing command makes to it, if any, without making it.
    pub fn inspection_notice(home: &Home) -> Result<Option<String>, ConfigError> {
        let path = home.agents_file();
        let Some(bytes) = read_existing(&path)? else {
            return Ok(None);
        };
        let found = version(&path, &bytes)?;
        if found == _agents_v4::VERSION {
            converted(home, &bytes)?;
            return Ok(Some(format!(
                "{}: schema_version {found} inspected as {VERSION}; {} converts it",
                path.display(),
                super::_layer::UPGRADE_DOOR
            )));
        }
        let state = home.agents_deployment_file();
        Ok(
            match next_write(&bytes, Deployment::load(&state).as_ref()) {
                NextWrite::Keep => None,
                NextWrite::Remove => Some(format!(
                    "{}: an unedited copy of earlier shipped defaults; the next writing command removes it and the shipped defaults apply",
                    path.display()
                )),
            },
        )
    }
}

/// What the next writing command does to `agents.yaml`.
#[derive(Debug, PartialEq, Eq)]
enum NextWrite {
    /// Nothing for this operation: the file is not a recognised copy.
    /// Whether it is valid is for [`Agents::parse`] to decide.
    Keep,
    /// Remove the file and then the deployment record: the record recognises
    /// the file as a copy an earlier release wrote and nobody edited.
    Remove,
}

/// The decision for `file` beside `record`, the readable deployment record
/// (`None` when there is none, or it is unreadable).
fn next_write(file: &[u8], record: Option<&Deployment>) -> NextWrite {
    if record.is_some_and(|record| record.recognises(file)) {
        return NextWrite::Remove;
    }
    NextWrite::Keep
}

/// Removes a recognised copy at `path`, then its record at `state`.
fn remove_copy(path: &Path, state: &Path) -> Result<(), ConfigError> {
    for removed in [path, state] {
        match crate::fsx::remove_file(removed) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(crate::fsx::FsError::Write {
                    path: removed.to_path_buf(),
                    source,
                }
                .into());
            }
        }
    }
    tracing::info!(event = "agents_defaults_copy_removed");
    Ok(())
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

/// What an ignored deployment record leaves, and how an operator returns to
/// the shipped defaults: told whether the record could not be read or could
/// not be understood.
const IGNORED_RECORD_RECOVERY: &str = "the record is ignored: agents.yaml stays as the user's overrides, still converted to the current shape; to return to the shipped defaults, remove agents.yaml together with this record once you have confirmed it holds no edits you want";

#[derive(Deserialize)]
struct Deployment {
    schema_version: u64,
    digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<String>,
}

impl Deployment {
    /// The record an earlier release kept of the defaults it deployed; `None`
    /// when there is none. A record that cannot be read or is in an unknown
    /// shape recognises nothing: the file beside it is kept and the command
    /// proceeds, because the record is only bookkeeping about instrukt's own
    /// earlier write and the person's file is never removed on a guess.
    fn load(state: &Path) -> Option<Self> {
        let bytes = match std::fs::read(state) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(
                    event = "agents_deployment_record_unreadable",
                    record = %state.display(),
                    %error,
                    "{IGNORED_RECORD_RECOVERY}"
                );
                return None;
            }
        };
        match Self::parse(&bytes) {
            Ok(record) => Some(record),
            Err(cause) => {
                tracing::warn!(
                    event = "agents_deployment_record_invalid",
                    record = %state.display(),
                    %cause,
                    "{IGNORED_RECORD_RECOVERY}"
                );
                None
            }
        }
    }

    /// A deployment record from its bytes, or why it recognises nothing.
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let record: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        if record.schema_version != DEPLOYMENT_VERSION {
            return Err(format!(
                "schema_version {} is not the supported {DEPLOYMENT_VERSION}",
                record.schema_version
            ));
        }
        Ok(record)
    }

    /// Whether `bytes` are what an earlier release itself wrote: the deployed
    /// defaults, or a write it recorded before making it.
    fn recognises(&self, bytes: &[u8]) -> bool {
        let found = hex::encode(Sha256::digest(bytes));
        self.digest == found || self.pending.as_deref() == Some(found.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{_agents::VERSION, SHIPPED_AGENTS};
    use serde_yaml_ng::Value;
    use std::path::Path;

    /// The deployment record an earlier release kept of `bytes`.
    fn record_of(bytes: &str) -> super::Deployment {
        use sha2::Digest as _;
        let record = serde_json::json!({
            "schema_version": 1,
            "digest": hex::encode(sha2::Sha256::digest(bytes.as_bytes())),
        });
        super::Deployment::parse(record.to_string().as_bytes()).unwrap()
    }

    /// The shipped defaults in the shape an earlier release wrote: the split
    /// orchestrator role the current shape retires.
    fn older_shape(text: &str) -> String {
        text.replacen("  todo-orchestrator:", "  work-orchestrator:", 1)
    }

    #[test]
    fn a_recognised_older_copy_is_removed_rather_than_converted() {
        let older = older_shape(SHIPPED_AGENTS);
        assert_eq!(
            super::next_write(older.as_bytes(), Some(&record_of(&older))),
            super::NextWrite::Remove
        );
    }

    #[test]
    fn an_edited_current_file_is_kept_as_it_is() {
        let edited = format!("{SHIPPED_AGENTS}# my own note\n");
        assert_eq!(
            super::next_write(edited.as_bytes(), Some(&record_of(SHIPPED_AGENTS))),
            super::NextWrite::Keep
        );
    }

    #[test]
    fn a_record_in_an_unknown_shape_recognises_nothing() {
        use sha2::Digest as _;
        let record = serde_json::json!({
            "schema_version": 2,
            "digest": hex::encode(sha2::Sha256::digest(SHIPPED_AGENTS.as_bytes())),
        });
        assert!(super::Deployment::parse(record.to_string().as_bytes()).is_err());
        assert!(super::Deployment::parse(b"{not a record").is_err());
    }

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
    fn upgrading_partial_choices_keeps_company_accounts_separate_and_inheritance_live() {
        let (_dir, home) = temp_home();
        let old = r#"schema_version: 4
default: {order: [claude, claude], tier: light}
roles:
  inherited: {github_app: author}
  named: {tier: premium}
  ordered: {order: [codex]}
profiles:
  codex: {light: [{model: custom, effort: medium}]}
  work:
    kind: codex
    instance: another
    light: [{model: light}]
    standard: [{model: ordinary}]
    strong: [{model: stronger}]
    premium: [{model: best, effort: low}, {model: best, effort: low}, {model: best, effort: high}]
"#;
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(home.agents_file(), old).unwrap();
        let pending = crate::config::machine_migration(&home).unwrap();
        assert!(super::Agents::check_current(&home).is_err());
        assert_eq!(std::fs::read_to_string(home.agents_file()).unwrap(), old);
        pending.apply(&home, |_| {}).unwrap();
        let agents = super::Agents::load(&home).unwrap();
        let name = |s| crate::ids::ProfileName::parse(s).unwrap();
        let work = name("work");
        let company = [work.clone(), name("claude"), work.clone()];
        let ordinary = agents.select(Some("named"), None).unwrap();
        let routed = agents.select(Some("named"), Some(&company)).unwrap();
        assert_eq!(&routed[2..], ordinary);
        assert!(ordinary.iter().all(|c| c.profile != work));
        assert_eq!(routed[0].profile, work);
        assert_eq!(routed[1].profile, work);
        assert_eq!(routed[0].effort, Some(crate::config::Effort::Low));
        assert_eq!(routed[1].effort, Some(crate::config::Effort::High));
        let ordered = agents.select(Some("ordered"), None).unwrap();
        assert_eq!(ordered.len(), 1);
        assert_eq!(ordered[0].effort, Some(crate::config::Effort::Medium));
        let revision = super::agents_revision(&home).unwrap();
        super::patch_agents(
            &home,
            &revision,
            &yaml("default: {candidates: [{profile: codex, model: changed}]}"),
        )
        .unwrap();
        let edited = super::Agents::load(&home).unwrap();
        assert_eq!(
            edited.select(Some("inherited"), None).unwrap(),
            edited.select(None, None).unwrap()
        );
        assert_eq!(edited.select(Some("named"), None).unwrap(), ordinary);
        assert!(
            edited
                .select(Some("inherited"), Some(&[work]))
                .unwrap()
                .is_empty()
        );
        assert!(crate::config::machine_migration(&home).unwrap().is_empty());
    }

    #[test]
    fn an_unused_invalid_chain_or_a_changed_source_never_gets_replaced() {
        let (_dir, home) = temp_home();
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(home.agents_file(), "schema_version: 4\n").unwrap();
        let pending = crate::config::machine_migration(&home).unwrap();
        let invalid = "schema_version: 4\nprofiles: {codex: {light: [{model: x, effort: bad}]}}";
        std::fs::write(home.agents_file(), invalid).unwrap();
        assert!(pending.apply(&home, |_| {}).is_err());
        assert!(crate::config::machine_migration(&home).is_err());
        assert_eq!(
            std::fs::read_to_string(home.agents_file()).unwrap(),
            invalid
        );
    }

    #[test]
    fn a_recognized_pending_copy_is_removed_only_on_upgrade() {
        let (_dir, home) = temp_home();
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let old = "schema_version: 4\nroles: {planner: {tier: light}}";
        std::fs::write(home.agents_file(), old).unwrap();
        let deployment = serde_json::json!({"schema_version":1,"digest":"earlier","pending":record_of(old).digest});
        std::fs::write(home.agents_deployment_file(), deployment.to_string()).unwrap();
        let migration = crate::config::machine_migration(&home).unwrap();
        assert!(super::Agents::converge_file(&home).is_err());
        assert!(home.agents_file().exists() && home.agents_deployment_file().exists());
        migration.apply(&home, |_| {}).unwrap();
        assert!(!home.agents_file().exists() && !home.agents_deployment_file().exists());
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
