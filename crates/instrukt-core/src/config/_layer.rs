//! Layer documents on disk: locating, reading, revisions, version checks,
//! migration, initialization and the locked, validated, atomic patch.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_yaml_ng::{Mapping, Value};
use sha2::{Digest, Sha256};

use super::_company_document;
use super::_error::{ConfigError, FindingKind, Findings};
use super::_merge::merge_patch;
use super::_schema::LayerKind;
use super::_validate::{findings_for, todos_on};
use crate::fsx::{LockGuard, atomic_write};
use crate::git;
use crate::home::{Home, OlderDocuments, Opening};
use crate::ids::ProjectSlug;

/// How long a layer write waits for another writer of the same document;
/// writes hold the lock for one read-modify-write only.
pub(super) const WRITE_LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The file name of both configuration layers.
pub const CONFIG_FILE_NAME: &str = "instrukt.yaml";

/// One addressable layer document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layer {
    /// The machine's `~/.instrukt/instrukt.yaml`.
    Global,
    /// The `instrukt.yaml` at the root of the repository at this path.
    Project(PathBuf),
    /// The `company.yaml` of the company home of this name
    /// (`~/.instrukt/companies/<name>/`), or inside a linked worktree
    /// `checkout` of that company repository when `Some`.
    Company {
        name: ProjectSlug,
        checkout: Option<PathBuf>,
    },
}

impl Layer {
    /// The primary company home layer for `name`.
    pub fn company(name: ProjectSlug) -> Self {
        Self::Company {
            name,
            checkout: None,
        }
    }

    /// The `company.yaml` layer for `name`, addressing `cwd`'s linked worktree
    /// when `cwd` is inside a linked worktree belonging to
    /// `~/.instrukt/companies/<name>`, otherwise the company home itself.
    pub fn company_at(home: &Home, name: &ProjectSlug, cwd: &Path) -> Result<Self, ConfigError> {
        let checkout = linked_company_worktree(home, name, cwd)?;
        Ok(Self::Company {
            name: name.clone(),
            checkout,
        })
    }

    /// The root directory containing a company's `company.yaml` when this is
    /// a `Company` layer.
    pub fn company_dir(&self, home: &Home) -> Option<PathBuf> {
        match self {
            Layer::Company { name, checkout } => {
                Some(checkout.clone().unwrap_or_else(|| home.company_dir(name)))
            }
            Layer::Global | Layer::Project(_) => None,
        }
    }

    /// The project layer of the repository containing `dir`.
    pub fn project_containing(dir: &Path) -> Result<Self, ConfigError> {
        match git::worktree_root(dir)? {
            Some(root) => Ok(Layer::Project(root)),
            None => Err(ConfigError::NotInProject {
                dir: dir.to_path_buf(),
            }),
        }
    }

    pub fn kind(&self) -> LayerKind {
        match self {
            Layer::Global => LayerKind::Global,
            Layer::Project(_) => LayerKind::Project,
            Layer::Company { .. } => LayerKind::Company,
        }
    }

    /// The document's canonical path: for a company, its `company.yaml`.
    /// Reads go through [`read_layer`]; this path keys the document's write
    /// lock and names it where it is absent.
    pub fn path(&self, home: &Home) -> PathBuf {
        match self {
            Layer::Global => home.global_config(),
            Layer::Project(root) => root.join(CONFIG_FILE_NAME),
            Layer::Company { name, checkout } => checkout
                .clone()
                .unwrap_or_else(|| home.company_dir(name))
                .join(_company_document::COMPANY_DOCUMENT),
        }
    }

    pub(crate) fn init_door(&self) -> String {
        match self {
            Layer::Global => "instrukt config init --global".into(),
            Layer::Project(_) => "instrukt config init".into(),
            Layer::Company { name, .. } => format!("instrukt config init --company {name}"),
        }
    }

    /// Whether the machine owns the document: only the global layer converts
    /// exclusively at the upgrade boundary
    /// (`project/instrukt/spec/feature/configuration/owned-files`). Both a
    /// project layer (`instrukt.yaml`) and a company repository's
    /// `company.yaml` are committed repository documents.
    pub(crate) fn machine_owned(&self) -> bool {
        matches!(self, Layer::Global)
    }

    /// The command that brings an older document of this layer current:
    /// `instrukt install` for a machine-owned document, `init` for a project
    /// layer.
    fn upgrade_door(&self) -> String {
        if self.machine_owned() {
            UPGRADE_DOOR.into()
        } else {
            self.init_door()
        }
    }
}

/// The upgrade boundary's door, named by every refusal of an older
/// machine-owned document.
const UPGRADE_DOOR: &str = "instrukt install";

/// An opaque digest of a layer document's content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision(String);

impl Revision {
    /// The revision of document content `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        let digest = Sha256::digest(bytes);
        Self(hex::encode(&digest[..8]))
    }

    /// A revision as a caller hands it back.
    pub fn from_text(text: &str) -> Self {
        Self(text.trim().to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Revision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A layer document as read from disk.
pub(crate) struct Document {
    pub(crate) bytes: Vec<u8>,
    pub(crate) value: Value,
}

/// Reads the document at `path`; `None` when it does not exist.
pub(crate) fn read(path: &Path) -> Result<Option<Document>, ConfigError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let value = parse(path, &bytes)?;
    Ok(Some(Document { bytes, value }))
}

/// The mode git records a symbolic link with.
const LINK_MODE: &str = "120000";

/// Returns the canonicalized `git rev-parse --git-common-dir` of `dir`, or
/// `None` when `dir` is outside any git repository.
fn git_common_dir(dir: &Path) -> Result<Option<PathBuf>, ConfigError> {
    let output = git::run_output(dir, ["rev-parse", "--git-common-dir"])?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("not a git repository")
            || stderr.contains("this operation must be run in a work tree")
        {
            return Ok(None);
        }
        return Err(ConfigError::Git(git::GitError::Failed {
            dir: dir.to_path_buf(),
            args: "rev-parse --git-common-dir".into(),
            status: output.status.to_string(),
            stderr: stderr.trim().to_owned(),
        }));
    }
    let raw = std::str::from_utf8(&output.stdout)
        .map_err(|_| {
            ConfigError::Git(git::GitError::NotUtf8 {
                dir: dir.to_path_buf(),
                args: "rev-parse --git-common-dir".into(),
            })
        })?
        .trim_end_matches('\n');
    let path = PathBuf::from(raw);
    let abs = if path.is_absolute() {
        path
    } else {
        dir.join(path)
    };
    let canonical = abs
        .canonicalize()
        .map_err(|source| ConfigError::Read { path: abs, source })?;
    Ok(Some(canonical))
}

/// Returns the root of the linked worktree containing `cwd` when `cwd` is
/// inside a linked worktree belonging to `~/.instrukt/companies/<name>`,
/// verified by comparing canonicalized `git rev-parse --git-common-dir`.
fn linked_company_worktree(
    home: &Home,
    name: &ProjectSlug,
    cwd: &Path,
) -> Result<Option<PathBuf>, ConfigError> {
    let company_home = home.company_dir(name);
    if !company_home.is_dir() || !cwd.is_dir() {
        return Ok(None);
    }
    // Only treat `company_home` as a git repository when it is itself a
    // repository root — never let git walk up to an ancestor directory.
    let Some(home_root) = git::worktree_root(&company_home)? else {
        return Ok(None);
    };
    let (Ok(home_root_canon), Ok(company_home_canon)) =
        (home_root.canonicalize(), company_home.canonicalize())
    else {
        return Ok(None);
    };
    if home_root_canon != company_home_canon {
        return Ok(None);
    }
    let Some(cwd_root) = git::worktree_root(cwd)? else {
        return Ok(None);
    };
    if let Ok(cwd_canon) = cwd_root.canonicalize()
        && cwd_canon == company_home_canon
    {
        return Ok(None);
    }
    let Some(cwd_common) = git_common_dir(&cwd_root)? else {
        return Ok(None);
    };
    let Some(home_common) = git_common_dir(&company_home)? else {
        return Ok(None);
    };
    if cwd_common == home_common {
        Ok(Some(cwd_root))
    } else {
        Ok(None)
    }
}

/// Reads a root configuration file (`file_name`, such as `instrukt.yaml` or
/// `company.yaml`) strictly from `refs/heads/<default_branch>` of the git
/// repository at `repo_root` via `git ls-tree` and `git cat-file blob`.
///
/// Refuses symbolic links (`120000`) fail-closed and returns `Ok(None)` when
/// the path is absent from that committed canonical tree.
pub fn committed_root_document(
    repo_root: &Path,
    file_name: &str,
) -> Result<Option<Vec<u8>>, ConfigError> {
    let path = repo_root.join(file_name);
    let worktree = git::worktree_root(repo_root)?;
    let is_repo_root = worktree.as_ref().is_some_and(|root| {
        root == repo_root
            || matches!(
                (root.canonicalize(), repo_root.canonicalize()),
                (Ok(a), Ok(b)) if a == b
            )
    });
    if !is_repo_root {
        return Err(ConfigError::Read {
            path,
            source: std::io::Error::other(format!(
                "{} is not a git repository root",
                repo_root.display()
            )),
        });
    }
    let branch = git::default_branch(repo_root, "origin")?;
    if branch.is_empty() {
        return Err(ConfigError::Read {
            path,
            source: std::io::Error::other("repository has no default branch"),
        });
    }
    let reference = format!("refs/heads/{branch}");
    let tip = git::run(
        repo_root,
        ["for-each-ref", "--format=%(objectname)", reference.as_str()],
    )?;
    let tip = tip.trim();
    if tip.is_empty() {
        return Err(ConfigError::Read {
            path,
            source: std::io::Error::other(format!("canonical branch `{reference}` has no commit")),
        });
    }
    let listing = git::run_bytes(repo_root, ["ls-tree", "-z", tip, "--", file_name])?;
    if listing.is_empty() {
        return Ok(None);
    }
    let mut blob_object: Option<String> = None;
    for record in listing.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let record = std::str::from_utf8(record).map_err(|_| ConfigError::Read {
            path: path.clone(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "non-UTF-8 git ls-tree output",
            ),
        })?;
        let Some((meta, entry_path)) = record.split_once('\t') else {
            continue;
        };
        if entry_path != file_name {
            continue;
        }
        let mut parts = meta.split(' ');
        let (Some(mode), Some(kind), Some(object)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(ConfigError::Read {
                path,
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("malformed git ls-tree entry for `{file_name}`"),
                ),
            });
        };
        if mode == LINK_MODE {
            return Err(if file_name == _company_document::COMPANY_DOCUMENT {
                ConfigError::LinkedCompanyDocument { path }
            } else {
                ConfigError::LinkedDocument { path }
            });
        }
        if kind != "blob" || !matches!(mode, "100644" | "100755") || object.is_empty() {
            return Err(ConfigError::Read {
                path,
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "committed `{file_name}` in `{reference}` is not a regular file (`{mode} {kind}`)"
                    ),
                ),
            });
        }
        blob_object = Some(object.to_owned());
        break;
    }
    let Some(object) = blob_object else {
        return Ok(None);
    };
    let bytes = git::run_bytes(repo_root, ["cat-file", "blob", &object])?;
    Ok(Some(bytes))
}

/// Reads and parses a committed root configuration file strictly from
/// `refs/heads/<default_branch>` of `repo_root`.
pub(crate) fn read_committed_root_document(
    repo_root: &Path,
    file_name: &str,
) -> Result<Option<Document>, ConfigError> {
    let Some(bytes) = committed_root_document(repo_root, file_name)? else {
        return Ok(None);
    };
    let path = repo_root.join(file_name);
    let value = parse(&path, &bytes)?;
    Ok(Some(Document { bytes, value }))
}

/// Reads `layer`'s document, with the path it was read from: a company's
/// `company.yaml`, the project layer, the machine's layer. `None` when there is none. Nothing is
/// converted.
pub(crate) fn read_layer(
    home: &Home,
    layer: &Layer,
) -> Result<Option<(PathBuf, Document)>, ConfigError> {
    let path = match layer {
        Layer::Company { name, checkout } => {
            let dir = checkout.clone().unwrap_or_else(|| home.company_dir(name));
            match _company_document::resolve_in(&dir)? {
                Some(path) => path,
                None => return Ok(None),
            }
        }
        Layer::Global | Layer::Project(_) => layer.path(home),
    };
    Ok(read(&path)?.map(|document| (path, document)))
}

fn parse(path: &Path, bytes: &[u8]) -> Result<Value, ConfigError> {
    let value: Value = serde_yaml_ng::from_slice(bytes).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })?;
    match value {
        Value::Null => Ok(Value::Mapping(Mapping::new())),
        Value::Mapping(_) => Ok(value),
        _ => Err(ConfigError::NotAMapping {
            path: path.to_path_buf(),
        }),
    }
}

/// How a document's `schema_version` compares with its kind's current one.
enum Version {
    Current,
    Older(u64),
    Newer(u64),
    /// Below the baseline this instrukt brings forward.
    Unsupported(u64),
    Unknown,
}

/// The refusal of a document at `path` of `kind` at schema version `found`,
/// below the baseline this instrukt brings forward.
fn unsupported(path: PathBuf, found: u64, kind: LayerKind) -> ConfigError {
    ConfigError::UnsupportedSchema {
        path,
        found,
        baseline: kind.baseline_schema_version(),
    }
}

fn version(value: &Value, kind: LayerKind) -> Version {
    let current = kind.current_schema_version();
    let baseline = kind.baseline_schema_version();
    match value.get("schema_version").and_then(Value::as_u64) {
        Some(v) if v == current => Version::Current,
        Some(v) if (1..baseline).contains(&v) => Version::Unsupported(v),
        Some(v) if (baseline..current).contains(&v) => Version::Older(v),
        Some(v) if v > current => Version::Newer(v),
        _ => Version::Unknown,
    }
}

/// Refuses a document a command other than `init` and publication cannot
/// use: one of a newer schema (upgrade instrukt), one below its kind's
/// baseline, or an older one (migrate it first). A document without a usable
/// version is left to validation.
pub(crate) fn require_usable(layer: &Layer, path: &Path, value: &Value) -> Result<(), ConfigError> {
    let current = layer.kind().current_schema_version();
    match version(value, layer.kind()) {
        Version::Current | Version::Unknown => Ok(()),
        Version::Newer(found) => Err(ConfigError::NewerSchema {
            path: path.to_path_buf(),
            found,
            current,
        }),
        Version::Unsupported(found) => Err(unsupported(path.to_path_buf(), found, layer.kind())),
        Version::Older(found) => Err(ConfigError::OlderSchema {
            path: path.to_path_buf(),
            found,
            current,
            door: layer.upgrade_door(),
        }),
    }
}

/// Reads a layer for a read command: absent is `None`; an unusable schema
/// version is refused. A project layer is read converted in memory. An older
/// machine-owned document is read converted in memory when `home`'s opening
/// says so, and refused with the `instrukt install` door otherwise. Nothing
/// is written.
pub(crate) fn read_usable(home: &Home, layer: &Layer) -> Result<Option<Value>, ConfigError> {
    if !converts_on_read(home, layer) {
        return match read_layer(home, layer)? {
            Some((path, doc)) => {
                require_usable(layer, &path, &doc.value)?;
                Ok(Some(doc.value))
            }
            None => Ok(None),
        };
    }
    Ok(inspect_layer(home, layer)?.value)
}

/// Like [`read_usable`] for a project layer, supplying the resolved `global`
/// layer so legacy map-over-map `runner.autostart` inheritance preserves
/// inherited global kinds.
pub(crate) fn read_project_usable(
    home: &Home,
    root: &Path,
    global: Option<&Value>,
) -> Result<Option<Value>, ConfigError> {
    let layer = Layer::Project(root.to_path_buf());
    Ok(inspect_layer_over(home, &layer, global)?.value)
}

/// Whether a read of `layer` under `home` takes an older document converted
/// in memory: always for a project layer, for a machine-owned document only
/// when the opening converts older documents.
fn converts_on_read(home: &Home, layer: &Layer) -> bool {
    !layer.machine_owned() || home.opening().older_documents() == OlderDocuments::ConvertInMemory
}

#[derive(Debug, serde::Serialize)]
pub struct LayerInspection {
    pub path: PathBuf,
    pub present: bool,
    pub schema_version: Option<u64>,
    pub migration: Option<String>,
    #[serde(skip)]
    pub(crate) retention_notice: Option<String>,
    #[serde(skip)]
    pub(crate) value: Option<Value>,
}
impl LayerInspection {
    /// The document as a read command uses it: converted to its kind's
    /// current version in memory; `None` when absent.
    pub fn value(&self) -> Option<&Value> {
        self.value.as_ref()
    }

    pub fn module_setting(&self, module: super::Module) -> Result<Option<bool>, ConfigError> {
        match self
            .value
            .as_ref()
            .and_then(|v| v.get("modules"))
            .and_then(|v| v.get(module.key()))
        {
            None => Ok(None),
            Some(Value::Bool(value)) => Ok(Some(*value)),
            Some(_) => Err(ConfigError::InvalidValue {
                key: format!("modules.{}", module.key()),
                message: "expected boolean".into(),
            }),
        }
    }
    pub fn project(&self) -> Result<Option<ProjectSlug>, ConfigError> {
        let Some(value) = self.value.as_ref().and_then(|v| v.get("project")) else {
            return Ok(None);
        };
        let text = value.as_str().unwrap_or_default();
        ProjectSlug::parse(text)
            .map(Some)
            .map_err(|source| ConfigError::Slug {
                path: self.path.clone(),
                source,
            })
    }
}
/// Why the machine layer cannot be loaded at all: it is unreadable, not
/// YAML, not a mapping, or its `schema_version` is missing or newer than this
/// instrukt knows. `None` when it is absent or loads; what validation finds
/// in a layer that loads stays with `instrukt config validate`.
pub fn unloadable_machine_layer(home: &Home) -> Option<ConfigError> {
    let path = Layer::Global.path(home);
    let document = match read(&path) {
        Ok(Some(document)) => document,
        Ok(None) => return None,
        Err(error) => return Some(error),
    };
    match version(&document.value, LayerKind::Global) {
        Version::Newer(found) => Some(ConfigError::NewerSchema {
            path,
            found,
            current: LayerKind::Global.current_schema_version(),
        }),
        Version::Unsupported(found) => Some(unsupported(path, found, LayerKind::Global)),
        Version::Unknown => Some(ConfigError::UnknownSchema { path }),
        Version::Current | Version::Older(_) => None,
    }
}

/// A current in-memory view, retaining the on-disk version and migration notice.
pub fn inspect_layer(home: &Home, layer: &Layer) -> Result<LayerInspection, ConfigError> {
    inspect_layer_over(home, layer, None)
}

pub(crate) fn inspect_layer_over(
    home: &Home,
    layer: &Layer,
    global: Option<&Value>,
) -> Result<LayerInspection, ConfigError> {
    let (path, document) = match read_layer(home, layer)? {
        Some((path, document)) => (path, Some(document)),
        None => (layer.path(home), None),
    };
    let mut view = LayerInspection {
        path: path.clone(),
        present: document.is_some(),
        schema_version: None,
        migration: None,
        retention_notice: None,
        value: None,
    };
    if let Some(document) = document {
        let value = document.value;
        view.schema_version = value.get("schema_version").and_then(Value::as_u64);
        if let Version::Older(from) = version(&value, layer.kind()) {
            let converts = if layer.machine_owned() {
                format!("`{UPGRADE_DOOR}` converts it")
            } else {
                "file migrates on the next writing command".to_owned()
            };
            view.migration = Some(format!(
                "{}: schema_version {from} inspected as {}; {converts}",
                path.display(),
                layer.kind().current_schema_version()
            ));
            if let Some(notice) = super::_migrate::retention_notice(&value, from, layer.kind()) {
                if let Some(migration) = &mut view.migration {
                    migration.push_str("; ");
                    migration.push_str(&notice);
                }
                view.retention_notice = Some(notice);
            }
        }
        view.value = Some(inspected_over(layer, &path, value, global)?);
    }
    Ok(view)
}

/// `raw`, a document of `layer` as read from `path`, as a read command uses
/// it: an older schema converted in memory, an unusable one refused. Nothing
/// is read or written.
pub(crate) fn inspected(layer: &Layer, path: &Path, value: Value) -> Result<Value, ConfigError> {
    inspected_over(layer, path, value, None)
}

pub(crate) fn inspected_over(
    layer: &Layer,
    path: &Path,
    mut value: Value,
    global: Option<&Value>,
) -> Result<Value, ConfigError> {
    if let Version::Older(_) = version(&value, layer.kind()) {
        value = super::_migrate::upcycle(value, layer.kind(), global);
    }
    require_usable(layer, path, &value)?;
    Ok(value)
}

/// The resolved global layer available when converting an older project layer
/// so legacy map-over-map `runner.autostart` inheritance stays intact.
fn global_for_project_conversion(home: &Home) -> Result<Option<Value>, ConfigError> {
    Ok(inspect_layer(home, &Layer::Global)?.value)
}

/// A committed project layer inspected without acquiring a Home or writing
/// its in-memory conversion back to the checkout.
pub(super) fn inspect_project_bytes(bytes: &[u8]) -> Result<Value, ConfigError> {
    let path = Path::new(CONFIG_FILE_NAME);
    std::str::from_utf8(bytes).map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, source),
    })?;
    let raw = parse(path, bytes)?;
    if matches!(version(&raw, LayerKind::Project), Version::Unknown) {
        return Err(ConfigError::UnknownSchema {
            path: path.to_path_buf(),
        });
    }
    let value = inspected(&Layer::Project(PathBuf::from(".")), path, raw)?;
    let findings = super::_schema::check(&value, LayerKind::Project)
        .into_iter()
        .map(|finding| super::_error::Finding {
            document: path.to_path_buf(),
            key: finding.key,
            kind: finding.kind,
            message: finding.message,
        })
        .collect::<Vec<_>>();
    if !findings.is_empty() {
        return Err(ConfigError::Invalid(Findings(findings)));
    }
    Ok(value)
}

/// The current revision of `layer`, read as [`read_usable`] reads it.
pub fn revision(home: &Home, layer: &Layer) -> Result<Revision, ConfigError> {
    read_usable(home, layer)?;
    match read_layer(home, layer)? {
        Some((_, doc)) => Ok(Revision::of(&doc.bytes)),
        None => Err(ConfigError::NoLayer {
            path: layer.path(home),
            door: layer.init_door(),
        }),
    }
}

/// Parses patch text: YAML that must be a mapping.
pub fn parse_patch(text: &str) -> Result<Value, ConfigError> {
    let value: Value = serde_yaml_ng::from_str(text).map_err(ConfigError::PatchParse)?;
    if value.is_mapping() {
        Ok(value)
    } else {
        Err(ConfigError::PatchNotAMapping)
    }
}

/// Applies merge `patch` to `layer`, only when the document is still at
/// `expected` and the whole result is valid; writes atomically and returns
/// the new revision. Of two patches from one revision, one succeeds and
/// the other is refused.
pub fn patch(
    home: &Home,
    layer: &Layer,
    expected: &Revision,
    patch: &Value,
) -> Result<Revision, ConfigError> {
    if !patch.is_mapping() {
        return Err(ConfigError::PatchNotAMapping);
    }
    let started = Instant::now();
    let _lock = LockGuard::acquire(&lock_path(home, &layer.path(home)), WRITE_LOCK_TIMEOUT)?;
    let Some((path, doc)) = read_layer(home, layer)? else {
        return Err(ConfigError::NoLayer {
            path: layer.path(home),
            door: layer.init_door(),
        });
    };
    let inspected_revision = Revision::of(&doc.bytes);
    // An older machine-owned document converts only at the upgrade boundary;
    // a project layer is converted by the write that applies the patch.
    if layer.machine_owned() {
        require_usable(layer, &path, &doc.value)?;
    }
    let global = if layer.kind() == LayerKind::Project
        && matches!(version(&doc.value, LayerKind::Project), Version::Older(_))
    {
        global_for_project_conversion(home)?
    } else {
        None
    };
    let (before, next) = patched(layer, &path, &doc, patch, global.as_ref())?;
    let current = Revision::of(&doc.bytes);
    if &inspected_revision != expected {
        return Err(ConfigError::RevisionMismatch {
            expected: expected.to_string(),
            current: current.to_string(),
        });
    }
    let findings = refused_findings(home, layer, &path, &before, &next)?;
    if !findings.is_empty() {
        return Err(ConfigError::Invalid(Findings(findings)));
    }
    let revision = write(&path, &doc.bytes, &next)?;
    tracing::debug!(
        event = "config_patched",
        path = %path.display(),
        from_revision = %expected,
        revision = %revision,
        duration_ms = elapsed_ms(started),
    );
    Ok(revision)
}

/// The findings for which a patch from `before` to `next` of `layer` at
/// `path` is refused: those of `next`, less the ones that already stood on
/// `before`. Todos already on stay a validation finding; only a write that
/// switches them on is refused for it. Automatic review already on stays a
/// finding; only a write that switches it on is refused for one.
fn refused_findings(
    home: &Home,
    layer: &Layer,
    path: &Path,
    before: &Value,
    next: &Value,
) -> Result<Vec<super::_error::Finding>, ConfigError> {
    // Judging the findings writes nothing, whatever the patch's opening.
    let mut findings = findings_for(&home.opened(Opening::Read), layer, path, next)?;
    if layer.kind() == LayerKind::Project {
        let global = read_usable(home, &Layer::Global)?;
        if todos_on(before, global.as_ref())? {
            findings.retain(|f| {
                f.kind != FindingKind::TodosNeedGitHub && f.kind != FindingKind::TodosNeedScreening
            });
        }
        if super::_review::review_on(before) {
            findings.retain(|f| f.key != super::_review::REVIEW_AUTOMATIC_KEY);
        }
    }
    if layer.kind() == LayerKind::Global {
        let before_effective = super::_effective::effective_value(Some(before), None)?;
        if super::_validate::thread_retention_unavailable(&before_effective).is_some() {
            findings.retain(|f| !super::withholds_thread_retention(f));
        }
        let read_home = home.opened(Opening::Read);
        if super::_llm::global_todos_need_screening(&read_home, before)? {
            findings.retain(|f| f.kind != FindingKind::TodosNeedScreening);
        }
    }
    Ok(findings)
}

/// The document `doc` of `layer` at `path` as it stands, converted to its
/// kind's current version in memory when older, and the document `patch` makes of
/// it.
pub(super) fn patched(
    layer: &Layer,
    path: &Path,
    doc: &Document,
    patch: &Value,
    global: Option<&Value>,
) -> Result<(Value, Value), ConfigError> {
    let mut before = doc.value.clone();
    if let Version::Older(_) = version(&before, layer.kind()) {
        before = super::_migrate::upcycle(before, layer.kind(), global);
    }
    require_usable(layer, path, &before)?;
    let mut next = before.clone();
    merge_patch(&mut next, patch);
    Ok((before, next))
}

/// The repository whose two identities must be ready before `patch`
/// applies to `layer` at `expected`: only for a patch that switches
/// automatic review on and that nothing on this computer already refuses.
/// Read without the document's lock, so GitHub is asked before it is
/// taken; the patch's own revision check binds what was judged to what is
/// written.
pub fn review_switch(
    home: &Home,
    layer: &Layer,
    expected: &Revision,
    patch: &Value,
) -> Result<Option<String>, ConfigError> {
    let Layer::Project(root) = layer else {
        return Ok(None);
    };
    let Some((path, doc)) = read_layer(home, layer)? else {
        return Ok(None);
    };
    if &Revision::of(&doc.bytes) != expected {
        return Ok(None);
    }
    let global = if matches!(version(&doc.value, LayerKind::Project), Version::Older(_)) {
        global_for_project_conversion(home)?
    } else {
        None
    };
    let (before, next) = patched(layer, &path, &doc, patch, global.as_ref())?;
    if !super::_review::switches_on(&before, &next)
        || !refused_findings(home, layer, &path, &before, &next)?.is_empty()
    {
        return Ok(None);
    }
    let global = read_usable(home, &Layer::Global)?;
    super::_review::repository(root, &next, global.as_ref())
}

/// The repository whose two identities must be ready for the project layer
/// `layer` as stored: none while it does not switch automatic review on.
pub fn review_target(home: &Home, layer: &Layer) -> Result<Option<String>, ConfigError> {
    let Layer::Project(root) = layer else {
        return Ok(None);
    };
    let Some(value) = read_usable(home, layer)? else {
        return Ok(None);
    };
    if !super::_review::review_on(&value) {
        return Ok(None);
    }
    let global = read_usable(home, &Layer::Global)?;
    super::_review::repository(root, &value, global.as_ref())
}

pub(super) fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// What [`init`] did to a layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitOutcome {
    Created,
    AlreadyCurrent,
    Migrated { from: u64 },
}

/// What [`migrate`] did to a layer document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationOutcome {
    /// There is no document.
    Absent,
    /// The document is at its kind's current version; untouched.
    AlreadyCurrent,
    /// The document was rewritten from version `from`.
    Migrated { from: u64 },
}

/// Checks `layer` for a path that is not an `instrukt config` writing verb —
/// publication, adoption, installation, ticks — and converts nothing on disk:
/// an older project layer is checked converted in memory, its file left as
/// committed; an older machine-owned document is refused with the
/// `instrukt install` door unless `home`'s opening reads it converted in
/// memory. Either way a newer, unsupported or unknown version is refused.
pub fn bring_current(home: &Home, layer: &Layer) -> Result<(), ConfigError> {
    let Some((path, doc)) = read_layer(home, layer)? else {
        return Ok(());
    };
    match version(&doc.value, layer.kind()) {
        Version::Current => Ok(()),
        Version::Older(_) if !converts_on_read(home, layer) => {
            require_usable(layer, &path, &doc.value)
        }
        Version::Older(_) => inspected(layer, &path, doc.value).map(drop),
        Version::Newer(found) => Err(ConfigError::NewerSchema {
            path,
            found,
            current: layer.kind().current_schema_version(),
        }),
        Version::Unsupported(found) => Err(unsupported(path, found, layer.kind())),
        Version::Unknown => Err(ConfigError::UnknownSchema { path }),
    }
}

/// The project layer document `bytes` of the repository rooted at `root`,
/// converted to the project layer's current schema version and rendered as [`migrate`]
/// writes it; `None` when it is already
/// current. A newer or unknown version is refused. The pre-commit hook
/// converts the version a commit is being made from with this.
pub fn converted_project_layer(
    home: &Home,
    root: &Path,
    bytes: &[u8],
) -> Result<Option<Vec<u8>>, ConfigError> {
    let path = root.join(CONFIG_FILE_NAME);
    let value = parse(&path, bytes)?;
    match version(&value, LayerKind::Project) {
        Version::Current => Ok(None),
        Version::Newer(found) => Err(ConfigError::NewerSchema {
            path,
            found,
            current: LayerKind::Project.current_schema_version(),
        }),
        Version::Unsupported(found) => Err(unsupported(path, found, LayerKind::Project)),
        Version::Unknown => Err(ConfigError::UnknownSchema { path }),
        Version::Older(_) => {
            let global = global_for_project_conversion(home)?;
            let value = super::_migrate::upcycle(value, LayerKind::Project, global.as_ref());
            render(&path, bytes, &value).map(Some)
        }
    }
}

/// Structural validation of a company document without consulting host-local
/// `agents.yaml`, `secrets.env`, or `mcp_clients`: checks `LayerKind::Company`
/// schema rules, required `company` (matching `expected_company` when given),
/// and structural `profiles` rules.
pub(super) fn validate_company_structure(
    path: &Path,
    value: &Value,
    expected_company: Option<&ProjectSlug>,
) -> Vec<super::_error::Finding> {
    let mut found = super::_schema::check(value, LayerKind::Company);
    match expected_company {
        Some(expected) => found.extend(super::_validate::company_identity(expected, value)),
        None if value.get("company").is_none() => found.push(super::_schema::KeyFinding::new(
            "company",
            FindingKind::Missing,
            "missing; a company document names its company (`company: <name>`)",
        )),
        None => {}
    }
    if let Some(profiles) = value.get("profiles") {
        super::_company::check_profiles_structure(profiles, &mut found);
    }
    found
        .into_iter()
        .map(|finding| super::_error::Finding {
            document: path.to_path_buf(),
            key: finding.key,
            kind: finding.kind,
            message: finding.message,
        })
        .collect()
}

/// The committed company settings document `bytes` of the repository rooted
/// at `root`, converted to the company document's current schema version and
/// rendered as [`migrate`] writes it; `None` when it is already current.
/// Older documents whose converted shape fails structural validation (such as
/// connectors lacking a required `handle`), as well as newer, unsupported, or
/// unknown versions, are refused. The pre-commit hook converts the version a
/// commit is being made from with this.
pub fn converted_company_document(
    root: &Path,
    bytes: &[u8],
) -> Result<Option<Vec<u8>>, ConfigError> {
    let path = root.join(_company_document::COMPANY_DOCUMENT);
    let value = parse(&path, bytes)?;
    match version(&value, LayerKind::Company) {
        Version::Current => Ok(None),
        Version::Newer(found) => Err(ConfigError::NewerSchema {
            path,
            found,
            current: LayerKind::Company.current_schema_version(),
        }),
        Version::Unsupported(found) => Err(unsupported(path, found, LayerKind::Company)),
        Version::Unknown => Err(ConfigError::UnknownSchema { path }),
        Version::Older(_) => {
            let migrated = super::_migrate::upcycle(value, LayerKind::Company, None);
            let findings = validate_company_structure(&path, &migrated, None);
            if !findings.is_empty() {
                return Err(ConfigError::Invalid(Findings(findings)));
            }
            render(&path, bytes, &migrated).map(Some)
        }
    }
}

/// Who converts a document on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Converter {
    /// `init`, the `config` writing verbs and the pre-commit hook: a project
    /// layer converts; an older machine-owned document is refused with the
    /// `instrukt install` door.
    Checkout,
    /// The upgrade boundary ([`super::MachineMigration`]), the one converter of
    /// machine-owned documents.
    UpgradeBoundary,
}

/// Brings `layer` to its kind's current schema version with its settings kept:
/// an older document is rewritten through the same atomic write as a patch;
/// a current one is left untouched; a newer one, or one below its kind's
/// baseline, is refused. An older machine-owned document converts only at the
/// upgrade boundary; here it is refused with the `instrukt install` door and
/// left as found. `init`, the `config` writing verbs and the pre-commit hook
/// run this.
pub fn migrate(home: &Home, layer: &Layer) -> Result<MigrationOutcome, ConfigError> {
    convert(home, layer, Converter::Checkout)
}

/// Brings `layer` current as `converter` may.
pub(super) fn convert(
    home: &Home,
    layer: &Layer,
    converter: Converter,
) -> Result<MigrationOutcome, ConfigError> {
    let _lock = LockGuard::acquire(&lock_path(home, &layer.path(home)), WRITE_LOCK_TIMEOUT)?;
    let started = Instant::now();
    let Some((path, doc)) = read_layer(home, layer)? else {
        return Ok(MigrationOutcome::Absent);
    };
    let current = layer.kind().current_schema_version();
    match version(&doc.value, layer.kind()) {
        Version::Current => Ok(MigrationOutcome::AlreadyCurrent),
        Version::Newer(found) => Err(ConfigError::NewerSchema {
            path,
            found,
            current,
        }),
        Version::Unsupported(found) => Err(unsupported(path, found, layer.kind())),
        Version::Unknown => Err(ConfigError::UnknownSchema { path }),
        Version::Older(_) if layer.machine_owned() && converter == Converter::Checkout => {
            require_usable(layer, &path, &doc.value).map(|()| MigrationOutcome::AlreadyCurrent)
        }
        Version::Older(from) => {
            let global = if layer.kind() == LayerKind::Project {
                global_for_project_conversion(home)?
            } else {
                None
            };
            let migrated = super::_migrate::upcycle(doc.value, layer.kind(), global.as_ref());
            if let Layer::Company { name, .. } = layer {
                let findings = validate_company_structure(&path, &migrated, Some(name));
                if !findings.is_empty() {
                    return Err(ConfigError::Invalid(Findings(findings)));
                }
            }
            let revision = write(&path, &doc.bytes, &migrated)?;
            tracing::debug!(
                event = "config_migrated",
                path = %path.display(),
                from_version = from,
                to_version = current,
                revision = %revision,
                duration_ms = elapsed_ms(started),
            );
            Ok(MigrationOutcome::Migrated { from })
        }
    }
}

/// Creates `layer` with its kind's current schema version (and, for a project,
/// its slug) when absent; migrates an existing project layer, and refuses an
/// older machine-owned document with the `instrukt install` door. The project slug is
/// `slug` when given, otherwise the primary worktree's folder name
/// normalized; an empty normalization is refused.
pub fn init(
    home: &Home,
    layer: &Layer,
    slug: Option<&ProjectSlug>,
) -> Result<InitOutcome, ConfigError> {
    let started = Instant::now();
    let path = layer.path(home);
    if let Layer::Company { name, checkout } = layer {
        let dir = checkout.clone().unwrap_or_else(|| home.company_dir(name));
        crate::fsx::create_dir_all(&dir).map_err(|source| ConfigError::CreateHome {
            path: dir.clone(),
            source,
        })?;
        _company_document::ignore_local_material(&dir)?;
        return _company_document::init_company(home, layer, name, &dir, started);
    }
    if path.exists() {
        return match migrate(home, layer)? {
            MigrationOutcome::Migrated { from } => Ok(InitOutcome::Migrated { from }),
            MigrationOutcome::AlreadyCurrent | MigrationOutcome::Absent => {
                Ok(InitOutcome::AlreadyCurrent)
            }
        };
    }
    let mut doc = Mapping::new();
    doc.insert(
        Value::String("schema_version".to_owned()),
        Value::Number(layer.kind().current_schema_version().into()),
    );
    if let Layer::Project(root) = layer {
        let slug = match slug {
            Some(slug) => slug.clone(),
            None => derived_slug(root)?,
        };
        doc.insert(
            Value::String("project".to_owned()),
            Value::String(slug.to_string()),
        );
    }
    let _lock = LockGuard::acquire(&lock_path(home, &path), WRITE_LOCK_TIMEOUT)?;
    if path.exists() {
        return Ok(InitOutcome::AlreadyCurrent);
    }
    let revision = write(&path, &[], &Value::Mapping(doc))?;
    tracing::debug!(
        event = "config_initialized",
        path = %path.display(),
        schema_version = layer.kind().current_schema_version(),
        revision = %revision,
        duration_ms = elapsed_ms(started),
    );
    Ok(InitOutcome::Created)
}

/// The primary worktree's folder name, normalized to a slug.
fn derived_slug(root: &Path) -> Result<ProjectSlug, ConfigError> {
    let listing = git::run(root, ["worktree", "list", "--porcelain"])?;
    let primary = listing
        .lines()
        .find_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
        .unwrap_or_else(|| root.to_path_buf());
    let folder = primary
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let normalized = normalize_slug(&folder);
    ProjectSlug::parse(&normalized).map_err(|_| ConfigError::EmptySlug { folder })
}

/// Lowercases, turns every run of characters other than ASCII letters and
/// digits into one `-`, and trims `-` from both ends.
pub(crate) fn normalize_slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_owned()
}

/// Writes `value` at `path`, keeping the editor-schema modeline its
/// previous bytes `before` open with, if any
/// (`docs/project/spec/feature/publication/editor-schemas.md`).
pub(super) fn write(path: &Path, before: &[u8], value: &Value) -> Result<Revision, ConfigError> {
    let bytes = render(path, before, value)?;
    atomic_write(path, &bytes)?;
    Ok(Revision::of(&bytes))
}

/// The bytes [`write`] stores for `value` at `path` whose previous bytes
/// were `before`: `before` edited in place where only the changed top-level
/// keys need new text, so comments and formatting elsewhere stay; otherwise
/// the whole value rendered anew below the previous modeline.
fn render(path: &Path, before: &[u8], value: &Value) -> Result<Vec<u8>, ConfigError> {
    if let Some(bytes) = super::_edit::edit_in_place(before, value) {
        return Ok(bytes);
    }
    if !before.is_empty() {
        tracing::warn!(
            event = "config_rendered_whole",
            path = %path.display(),
            "the document is not a block-style mapping of plain keys; it is rendered anew and its comments are not kept"
        );
    }
    let rendered = super::_render::render_yaml(value).map_err(|source| ConfigError::Render {
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = match crate::modeline::leading(before) {
        Some(line) => [line, b"\n"].concat(),
        None => Vec::new(),
    };
    bytes.extend_from_slice(rendered.as_bytes());
    Ok(bytes)
}

/// The lock serializing writers of the document at `path`, keyed by its
/// folder and its own file name, so a company's `company.yaml` and the
/// project layer beside it never share one. It lives in the home, never
/// beside a project's document.
pub fn document_lock_path(home: &Home, path: &Path) -> PathBuf {
    lock_path(home, path)
}

pub(super) fn lock_path(home: &Home, path: &Path) -> PathBuf {
    let canonical = path
        .parent()
        .and_then(|dir| dir.canonicalize().ok())
        .zip(path.file_name())
        .map(|(dir, name)| dir.join(name))
        .unwrap_or_else(|| path.to_path_buf());
    let digest = Sha256::digest(canonical.to_string_lossy().as_bytes());
    home.locks_dir()
        .join(format!("config-{}.lock", hex::encode(&digest[..8])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};

    #[test]
    fn folder_names_normalize_to_valid_slugs() {
        for folder in ["My Project_v2", "--Ünïcode--", "a  b", "UPPER.case"] {
            let slug = normalize_slug(folder);
            assert!(ProjectSlug::parse(&slug).is_ok(), "{folder}");
            assert_eq!(normalize_slug(&slug), slug, "normalizing is idempotent");
        }
        assert!(normalize_slug("___").is_empty());
    }

    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    #[test]
    fn only_a_document_of_the_current_or_an_unknown_version_is_usable() {
        let layer = Layer::Global;
        let path = Path::new("instrukt.yaml");
        let newer = format!("schema_version: {}\n", GLOBAL_SCHEMA_VERSION + 1);
        assert!(matches!(
            require_usable(&layer, path, &yaml(&newer)),
            Err(ConfigError::NewerSchema { .. })
        ));
        let current = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n");
        assert!(require_usable(&layer, path, &yaml(&current)).is_ok());
        assert!(require_usable(&layer, path, &yaml("project: p\n")).is_ok());
    }

    #[test]
    fn a_document_below_its_kinds_baseline_is_refused_naming_the_file_and_its_version() {
        let layer = Layer::Global;
        let path = Path::new("instrukt.yaml");
        let below = layer.kind().baseline_schema_version() - 1;
        let refused = require_usable(&layer, path, &yaml(&format!("schema_version: {below}\n")));
        assert!(
            matches!(
                &refused,
                Err(ConfigError::UnsupportedSchema { path: named, found, .. })
                    if named == path && *found == below
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn a_current_committed_project_layer_needs_no_conversion() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let root = Path::new("repo");
        let current = format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: p\n");
        assert_eq!(
            converted_project_layer(&home, root, current.as_bytes()).unwrap(),
            None
        );
        let newer = format!("schema_version: {}\n", PROJECT_SCHEMA_VERSION + 1);
        assert!(matches!(
            converted_project_layer(&home, root, newer.as_bytes()),
            Err(ConfigError::NewerSchema { .. })
        ));
    }

    #[test]
    fn revisions_follow_content_only() {
        assert_eq!(Revision::of(b"a: 1\n"), Revision::of(b"a: 1\n"));
        assert_ne!(Revision::of(b"a: 1\n"), Revision::of(b"a: 2\n"));
    }

    #[test]
    fn a_patch_leaves_automatic_review_on_while_a_finding_at_it_stands() {
        let dir = std::env::temp_dir().join(format!(
            "instrukt-layer-review-standing-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = Home::at_user_home(dir.join("user"));
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(
            home.root().join(CONFIG_FILE_NAME),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"),
        )
        .unwrap();
        let root = dir.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        // Events are off and nothing is published: findings stand at the
        // setting, which is already on.
        std::fs::write(
            root.join(CONFIG_FILE_NAME),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ngithub:\n  repository: acme/demo\nreview:\n  automatic: true\n"
            ),
        )
        .unwrap();
        let layer = Layer::Project(root.clone());
        let expected = revision(&home, &layer).unwrap();
        let patched = patch(&home, &layer, &expected, &yaml("board: acme/1"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(patched.is_ok(), "{patched:?}");
    }

    #[test]
    fn switching_automatic_review_on_asks_for_readiness_while_a_finding_that_already_stood_remains()
    {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().join("user"));
        std::fs::create_dir_all(home.root().join("state")).unwrap();
        // Runner runtime is configured, without event transport yet (non-blocking).
        super::super::_runtime::install_fixture();
        std::fs::write(
            home.root().join(CONFIG_FILE_NAME),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"),
        )
        .unwrap();
        std::fs::write(
            home.index_file(),
            format!(
                "schema_version: 2\nsnippets:\n- id: {id}\n  description: d\n  type: procedure\n  scope: global\n  domain: sdlc\n  path: {id}.md\n  source_project: instrukt\n  role: {role}\n  subscriptions: [{event}]\n  subscription_home: project\n",
                id = super::super::_review::REVIEW_PROCEDURE,
                role = super::super::_review::REVIEW_ROLE,
                event = super::super::_review::REVIEW_NEEDED_EVENT,
            ),
        )
        .unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(CONFIG_FILE_NAME),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ngithub:\n  repository: acme/demo\n"
            ),
        )
        .unwrap();
        let layer = Layer::Project(root);
        let expected = revision(&home, &layer).unwrap();
        let on = yaml("review: {automatic: true}");
        assert_eq!(
            review_switch(&home, &layer, &expected, &on).unwrap(),
            Some("acme/demo".to_owned()),
            "the identities' readiness is asked before the write"
        );
    }

    #[test]
    fn a_patch_must_be_a_mapping() {
        assert!(parse_patch("a: 1").is_ok());
        for bad in ["[1]", "3", ""] {
            assert!(matches!(
                parse_patch(bad),
                Err(ConfigError::PatchNotAMapping)
            ));
        }
    }

    fn legacy_inheritance_fixture() -> (tempfile::TempDir, Home, PathBuf, Vec<u8>) {
        super::super::_runtime::install_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(
            home.global_config(),
            format!(
                "schema_version: {}\nrunner:\n  runtime: t3\n  autostart:\n    enabled: true\n    prep: {{enabled: true, feature: true, change: false, bug: false, task: false}}\n    work: {{enabled: true, feature: true, change: false, bug: false, task: false}}\n",
                super::super::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let legacy = b"schema_version: 6\nproject: demo\nmodules: {todos: false}\nrunner:\n  autostart:\n    bug: true\n";
        std::fs::write(root.join(CONFIG_FILE_NAME), legacy).unwrap();
        (dir, home, root, legacy.to_vec())
    }

    #[test]
    fn patch_converting_v6_project_kind_map_preserves_inherited_global_kinds() {
        let (_dir, home, root, _legacy) = legacy_inheritance_fixture();
        let layer = Layer::Project(root.clone());
        let expected = revision(&home, &layer).unwrap();
        patch(&home, &layer, &expected, &yaml("board: acme/7\n")).unwrap();

        let written: Value =
            serde_yaml_ng::from_str(&std::fs::read_to_string(root.join(CONFIG_FILE_NAME)).unwrap())
                .unwrap();
        assert_eq!(
            written["schema_version"].as_u64(),
            Some(PROJECT_SCHEMA_VERSION)
        );
        assert!(
            written["runner"]["autostart"]["prep"]
                .get("feature")
                .is_none()
        );
        let cfg = super::super::Configuration::load(&home, Some(&root))
            .unwrap()
            .runner_autostart()
            .unwrap();
        assert!(cfg.allows(super::super::AutostartPhase::Prep, "feature"));
        assert!(cfg.allows(super::super::AutostartPhase::Prep, "bug"));
        assert!(!cfg.allows(super::super::AutostartPhase::Prep, "change"));
        assert!(!cfg.allows(super::super::AutostartPhase::Prep, "task"));
    }

    #[test]
    fn migrate_converting_v6_project_kind_map_preserves_inherited_global_kinds() {
        let (_dir, home, root, _legacy) = legacy_inheritance_fixture();
        let layer = Layer::Project(root.clone());
        assert_eq!(
            migrate(&home, &layer).unwrap(),
            MigrationOutcome::Migrated { from: 6 }
        );

        let written: Value =
            serde_yaml_ng::from_str(&std::fs::read_to_string(root.join(CONFIG_FILE_NAME)).unwrap())
                .unwrap();
        assert!(
            written["runner"]["autostart"]["prep"]
                .get("feature")
                .is_none()
        );
        let cfg = super::super::Configuration::load(&home, Some(&root))
            .unwrap()
            .runner_autostart()
            .unwrap();
        assert!(cfg.allows(super::super::AutostartPhase::Prep, "feature"));
        assert!(cfg.allows(super::super::AutostartPhase::Prep, "bug"));
        assert!(!cfg.allows(super::super::AutostartPhase::Prep, "change"));
        assert!(!cfg.allows(super::super::AutostartPhase::Prep, "task"));
    }

    #[test]
    fn converted_project_layer_preserves_inherited_global_kinds_for_pre_commit() {
        let (_dir, home, root, legacy) = legacy_inheritance_fixture();
        let converted = converted_project_layer(&home, &root, &legacy)
            .unwrap()
            .expect("v6 project layer converts to v7");
        std::fs::write(root.join(CONFIG_FILE_NAME), &converted).unwrap();

        let written: Value = serde_yaml_ng::from_slice(&converted).unwrap();
        assert_eq!(
            written["schema_version"].as_u64(),
            Some(PROJECT_SCHEMA_VERSION)
        );
        assert!(
            written["runner"]["autostart"]["prep"]
                .get("feature")
                .is_none()
        );
        let cfg = super::super::Configuration::load(&home, Some(&root))
            .unwrap()
            .runner_autostart()
            .unwrap();
        assert!(cfg.allows(super::super::AutostartPhase::Prep, "feature"));
        assert!(cfg.allows(super::super::AutostartPhase::Prep, "bug"));
        assert!(!cfg.allows(super::super::AutostartPhase::Prep, "change"));
        assert!(!cfg.allows(super::super::AutostartPhase::Prep, "task"));
    }

    #[test]
    fn committed_root_document_returns_none_when_absent_and_company_at_resolves_linked_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().join("home"));
        let company = ProjectSlug::parse("acme").unwrap();
        let company_home = home.company_dir(&company);
        std::fs::create_dir_all(&company_home).unwrap();
        git::run(&company_home, ["init", "--quiet", "--initial-branch=main"]).unwrap();
        git::run(&company_home, ["config", "user.email", "test@example.com"]).unwrap();
        git::run(&company_home, ["config", "user.name", "Test"]).unwrap();
        std::fs::write(company_home.join("README.md"), "acme\n").unwrap();
        git::run(&company_home, ["add", "README.md"]).unwrap();
        git::run(&company_home, ["commit", "--quiet", "-m", "initial"]).unwrap();

        // Absent on committed `main` returns Ok(None), even if uncommitted file sits on disk.
        std::fs::write(
            company_home.join("company.yaml"),
            "schema_version: 8\ncompany: acme\n",
        )
        .unwrap();
        assert_eq!(
            committed_root_document(&company_home, "company.yaml").unwrap(),
            None
        );

        let worktree = dir.path().join("acme-wt");
        git::run(
            &company_home,
            [
                "worktree",
                "add",
                "--quiet",
                "-b",
                "feat/edit",
                worktree.to_str().unwrap(),
            ],
        )
        .unwrap();
        let nested = worktree.join("docs");
        std::fs::create_dir_all(&nested).unwrap();
        let canonical_wt = worktree.canonicalize().unwrap();

        // Inside linked worktree (root or subdir) resolves to `<worktree>/company.yaml`.
        let from_wt = Layer::company_at(&home, &company, &nested).unwrap();
        assert_eq!(
            from_wt,
            Layer::Company {
                name: company.clone(),
                checkout: Some(canonical_wt.clone()),
            }
        );
        assert_eq!(from_wt.path(&home), canonical_wt.join("company.yaml"));

        // Primary home checkout and unrelated directories resolve to `~/.instrukt/companies/<name>/company.yaml`.
        let from_primary = Layer::company_at(&home, &company, &company_home).unwrap();
        assert_eq!(from_primary, Layer::company(company.clone()));
        assert_eq!(from_primary.path(&home), company_home.join("company.yaml"));

        let unrelated = dir.path().join("other");
        std::fs::create_dir_all(&unrelated).unwrap();
        let from_other = Layer::company_at(&home, &company, &unrelated).unwrap();
        assert_eq!(from_other, Layer::company(company));
    }
}
