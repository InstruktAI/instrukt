//! The write fence: real locations this process refuses to write.
//!
//! The launching process names them in `INSTRUKT_WRITE_FENCE`, read once at
//! startup through the typed environment, together with a place of its own
//! where each refusal is recorded. A development build adds the live home
//! `$HOME/.instrukt` and the installed binary `$HOME/.local/bin/instrukt` to
//! whatever the variable names. A write whose target lies under a fenced
//! location, as the file system stands when the write is checked, is refused
//! before it happens: a line in the record, a line on stderr, a [`Refusal`]
//! error that travels through the operation's own error and rollback path,
//! and exit status [`EXIT`] when the binary ends.
//!
//! It is not a sandbox: external subprocesses, hardlink aliases, and
//! concurrent path retargeting between check and write are outside its scope.

use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// The variable naming the fenced locations, separated as `PATH` is. One
/// entry may instead be `record=<directory>`: the launcher's directory
/// holding the [`RECORD`] file each refusal is appended to.
pub const VARIABLE: &str = "INSTRUKT_WRITE_FENCE";
/// The prefix of the entry naming the record's directory.
pub const RECORD_ENTRY: &str = "record=";
/// The record file in that directory. The launcher creates it; this process
/// only appends to it.
pub const RECORD: &str = "refusals";
/// The exit status of a process that refused a write at its fence.
pub const EXIT: u8 = 86;

/// How many symbolic links one path may pass through before it is taken
/// as written; the operating system refuses deeper chains itself.
const MAX_LINKS: usize = 40;

/// What [`VARIABLE`] says: the fenced locations and where refusals go.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Setting {
    pub roots: Vec<PathBuf>,
    pub record: Option<PathBuf>,
}

impl Setting {
    /// Reads the variable's value; a relative fenced entry is ignored, as
    /// it names no real location.
    pub fn parse(value: &str) -> Self {
        let mut setting = Self::default();
        for entry in std::env::split_paths(value) {
            match entry
                .to_str()
                .and_then(|text| text.strip_prefix(RECORD_ENTRY))
            {
                Some(record) => setting.record = Some(PathBuf::from(record)),
                None if entry.is_absolute() => setting.roots.push(entry),
                None => {}
            }
        }
        setting
    }
}

/// Why a root is fenced: explicit `INSTRUKT_WRITE_FENCE` entry, or automatic
/// development-build protection of live-home locations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RootSource {
    EnvVariable,
    DevBuild,
}

impl std::fmt::Display for RootSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EnvVariable => write!(f, "{VARIABLE} keeps off limits"),
            Self::DevBuild => f.write_str("development builds keep off limits"),
        }
    }
}

#[derive(Debug, Clone)]
struct FencedRoot {
    path: PathBuf,
    origin: RootSource,
}

/// A write the fence refused.
#[derive(Debug, thiserror::Error)]
#[error(
    "write refused at the fence: {} resolves to {}, under {} which {}",
    path.display(),
    target.display(),
    root.display(),
    origin
)]
pub struct Refusal {
    path: PathBuf,
    target: PathBuf,
    root: PathBuf,
    origin: RootSource,
}

/// The fence's record could not be opened, so nothing is run.
#[derive(Debug, thiserror::Error)]
#[error("the write fence's record {} cannot be used: {source}", path.display())]
pub struct RecordUnavailable {
    path: PathBuf,
    source: io::Error,
}

struct Fence {
    roots: Vec<FencedRoot>,
    record: Option<Record>,
}

/// The record, open for appending, and the directory it was reached in.
struct Record {
    directory: rustix::fd::OwnedFd,
    file: Mutex<std::fs::File>,
}

static FENCE: OnceLock<Fence> = OnceLock::new();
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Fences `setting` and any automatic `dev_roots` for the rest of this
/// process. `setting.roots` come first so explicit `INSTRUKT_WRITE_FENCE`
/// entries keep their precedence and wording; `dev_roots` follow for
/// non-release builds. No roots install nothing; a second installation changes
/// nothing.
pub fn install_with_dev_roots(
    setting: &Setting,
    dev_roots: &[PathBuf],
) -> Result<(), RecordUnavailable> {
    let mut roots: Vec<FencedRoot> = setting
        .roots
        .iter()
        .cloned()
        .map(|path| FencedRoot {
            path,
            origin: RootSource::EnvVariable,
        })
        .collect();
    roots.extend(dev_roots.iter().cloned().map(|path| FencedRoot {
        path,
        origin: RootSource::DevBuild,
    }));
    if roots.is_empty() {
        return Ok(());
    }
    let record = match &setting.record {
        Some(directory) => Some(open_record(&roots, directory)?),
        None => None,
    };
    let _ = FENCE.set(Fence { roots, record });
    Ok(())
}

fn open_record(roots: &[FencedRoot], directory: &Path) -> Result<Record, RecordUnavailable> {
    use rustix::fs::{Mode, OFlags};
    let path = directory.join(RECORD);
    let unavailable = |source: io::Error| RecordUnavailable {
        path: path.clone(),
        source,
    };
    let place = std::fs::canonicalize(directory).map_err(unavailable)?;
    if let Some(root) = roots.iter().find(|root| path_under(&place, &root.path)) {
        return Err(unavailable(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("it lies under the fenced {}", root.path.display()),
        )));
    }
    let dir = rustix::fs::open(
        &place,
        OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| unavailable(error.into()))?;
    let file = rustix::fs::openat(
        &dir,
        RECORD,
        OFlags::WRONLY | OFlags::APPEND | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| unavailable(error.into()))?;
    let file = std::fs::File::from(file);
    let meta = file.metadata().map_err(unavailable)?;
    if !meta.file_type().is_file() {
        return Err(unavailable(io::Error::new(
            io::ErrorKind::InvalidInput,
            "it is not a regular file",
        )));
    }
    Ok(Record {
        directory: dir,
        file: Mutex::new(file),
    })
}

/// Whether a fence is installed in this process.
pub fn active() -> bool {
    FENCE.get().is_some()
}

/// Whether this process refused a write at its fence.
pub fn refused() -> bool {
    REFUSED.load(Ordering::SeqCst)
}

/// Admits a write to `path`, or refuses it when the path itself or what it
/// resolves to lies under a fenced location.
pub fn admit(path: &Path) -> io::Result<()> {
    let Some(fence) = FENCE.get() else {
        return Ok(());
    };
    let places = entry_and_target(path);
    let roots: Vec<(&FencedRoot, Vec<PathBuf>)> = fence
        .roots
        .iter()
        .map(|root| (root, entry_and_target(&root.path)))
        .collect();
    for target in &places {
        if let Some((root, _)) = roots
            .iter()
            .find(|(_, root_places)| root_places.iter().any(|rp| under(target, rp)))
        {
            return Err(refuse(fence, path, target, &root.path, root.origin));
        }
    }
    Ok(())
}

/// Whether `path` lies under any installed fenced root, without recording a
/// refusal or emitting diagnostics.
pub(super) fn is_fenced(path: &Path) -> bool {
    let Some(fence) = FENCE.get() else {
        return false;
    };
    let places = entry_and_target(path);
    fence.roots.iter().any(|root| {
        let root_places = entry_and_target(&root.path);
        places
            .iter()
            .any(|place| root_places.iter().any(|rp| under(place, rp)))
    })
}

/// Whether `candidate` itself or what it resolves to lies at or under `root`
/// (or where `root` leads when `root` is a symbolic link).
pub(crate) fn path_under(candidate: &Path, root: &Path) -> bool {
    let places = entry_and_target(candidate);
    let root_places = entry_and_target(root);
    places
        .iter()
        .any(|place| root_places.iter().any(|rp| under(place, rp)))
}

fn refuse(fence: &Fence, path: &Path, target: &Path, root: &Path, origin: RootSource) -> io::Error {
    REFUSED.store(true, Ordering::SeqCst);
    let refusal = Refusal {
        path: path.to_path_buf(),
        target: target.to_path_buf(),
        root: root.to_path_buf(),
        origin,
    };
    let line = format!("instrukt: {refusal}");
    let unrecorded = fence.record.as_ref().and_then(|record| {
        let appended = record
            .file
            .lock()
            .map_err(|_| io::Error::other("the record's lock is poisoned"))
            .and_then(|mut file| writeln!(file, "{line}"));
        appended.err().map(|error| {
            let removed =
                rustix::fs::unlinkat(&record.directory, RECORD, rustix::fs::AtFlags::empty());
            (error, removed)
        })
    });
    let _ = writeln!(io::stderr(), "{line}");
    if let Some((error, removed)) = unrecorded {
        let outcome = match removed {
            Ok(()) => "the record was removed".to_owned(),
            Err(removal) => format!("the record could not be removed either: {removal}"),
        };
        let _ = writeln!(
            io::stderr(),
            "instrukt: the write fence's record could not keep this refusal: {error}; {outcome}"
        );
    }
    io::Error::new(io::ErrorKind::PermissionDenied, refusal)
}

/// Whether `error` is, or carries, a refusal at the fence.
pub fn is_refusal(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(error) = current {
        if error.is::<Refusal>()
            || error
                .downcast_ref::<io::Error>()
                .and_then(io::Error::get_ref)
                .is_some_and(|inner| inner.is::<Refusal>())
        {
            return true;
        }
        current = error.source();
    }
    false
}

/// The entry `path` names (its parent resolved, its own name kept) and where
/// `path` leads when followed through symlinks; deduplicated when equal.
fn entry_and_target(path: &Path) -> Vec<PathBuf> {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let target = resolved_path(&abs);
    let mut places = Vec::with_capacity(2);
    if let (Some(parent), Some(name)) = (abs.parent(), abs.file_name()) {
        let entry = resolved_path(parent).join(name);
        if entry != target {
            places.push(entry);
        }
    }
    places.push(target);
    places
}

/// Resolves `path` to an absolute path by canonicalizing its deepest existing
/// ancestor (following symlinks, including dangling ones, up to [`MAX_LINKS`])
/// and carrying any missing trailing components forward.
pub(super) fn resolved_path(path: &Path) -> PathBuf {
    let mut pending = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    if let Ok(canon) = std::fs::canonicalize(&pending) {
        return canon;
    }
    let mut links = 0;
    loop {
        let mut out = PathBuf::new();
        let mut exists = true;
        let mut through = None;
        let components: Vec<Component<'_>> = pending.components().collect();
        for (at, component) in components.iter().enumerate() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                Component::Normal(name) => {
                    let next = out.join(name);
                    if !exists {
                        out = next;
                        continue;
                    }
                    match std::fs::symlink_metadata(&next) {
                        Ok(meta) if meta.file_type().is_symlink() && links < MAX_LINKS => {
                            if let Ok(target) = std::fs::read_link(&next) {
                                let mut redirected = out.join(target);
                                redirected.extend(&components[at + 1..]);
                                through = Some(redirected);
                                break;
                            }
                            out = next;
                            exists = false;
                        }
                        Ok(_) => {
                            out = std::fs::canonicalize(&next).unwrap_or(next);
                        }
                        Err(_) => {
                            out = next;
                            exists = false;
                        }
                    }
                }
                other => out.push(other),
            }
        }
        match through {
            Some(next) => {
                links += 1;
                pending = next;
            }
            None => return out,
        }
    }
}

/// Component-aware prefix check: whether `target` lies at or under `root`.
/// On macOS, components compare case-insensitively so absent components
/// (such as `.INSTRUKT` beside `.instrukt`) cannot slip past APFS case folding.
fn under(target: &Path, root: &Path) -> bool {
    #[cfg(not(target_os = "macos"))]
    {
        target.starts_with(root)
    }
    #[cfg(target_os = "macos")]
    {
        let mut target_parts = target.components();
        root.components().all(|r| {
            target_parts.next().is_some_and(|t| {
                r == t
                    || match (r.as_os_str().to_str(), t.as_os_str().to_str()) {
                        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
                        _ => false,
                    }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_resolve_wherever_they_sit_and_dangling_ones_too() {
        let scratch = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(scratch.path()).unwrap();
        let fenced = base.join("live");
        std::fs::create_dir_all(fenced.join("dir")).unwrap();
        std::os::unix::fs::symlink(&fenced, base.join("to-live")).unwrap();
        std::os::unix::fs::symlink("live/missing", base.join("dir-link")).unwrap();
        assert_eq!(
            resolved_path(&base.join("to-live/dir/new.yaml")),
            fenced.join("dir/new.yaml")
        );
        assert_eq!(
            resolved_path(&base.join("dir-link")),
            fenced.join("missing")
        );
        assert_eq!(
            resolved_path(&base.join("live/dir/../../to-live/./dir")),
            fenced.join("dir")
        );
    }

    #[test]
    fn the_setting_names_its_record_beside_the_fenced_locations() {
        let setting = Setting::parse("/live/home:record=/test/fence:relative/entry:/live/.t3");
        assert_eq!(
            setting,
            Setting {
                roots: vec![PathBuf::from("/live/home"), PathBuf::from("/live/.t3")],
                record: Some(PathBuf::from("/test/fence")),
            }
        );
    }

    #[test]
    fn path_under_resolves_symlinks_ancestors_and_component_boundaries() {
        let scratch = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(scratch.path()).unwrap();
        let live = base.join("user/.instrukt");
        std::fs::create_dir_all(&live).unwrap();
        let link = base.join("alias");
        std::os::unix::fs::symlink(&live, &link).unwrap();
        let dangling = base.join("dangling");
        std::os::unix::fs::symlink(live.join("missing/child"), &dangling).unwrap();

        assert!(path_under(&live, &live));
        assert!(path_under(&live.join("state/instrukt.db"), &live));
        assert!(path_under(&link, &live));
        assert!(path_under(&link.join("nested"), &live));
        assert!(path_under(&dangling, &live));
        assert!(!path_under(&base.join("user/.instrukt-dev"), &live));
        assert!(!path_under(&base.join("isolated"), &live));
    }
}
