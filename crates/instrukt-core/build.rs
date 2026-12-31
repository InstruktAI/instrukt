//! Compile the release-authored sources owned by publication and configuration,
//! and the binary's build identity.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const BASE: &str = "docs/domain/company-base";
const UNITS: &str = "docs/_compressed/domain/company-base";
const OVERVIEW: &str = "docs/_assets/company-home/company.md";
const READING: &str = "docs/_assets/publication/knowledge-reading.md";

/// Maximum width of `BUILD_VERSION` (computer fleet compatibility bound).
const MAX_VERSION_WIDTH: usize = 64;

/// Git repository environment variables stripped before inspecting the local
/// release checkout so ambient hooks or caller repositories cannot redirect it.
const GIT_REPO_ENV: [&str; 15] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

enum SourceIdentity {
    Stable,
    Edge,
    Local(String),
}

pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let root = manifest_dir.join("../..");
    let (source, has_release_override) = build_version()?;
    release_identity(&root, &source, has_release_override)?;
    let mut paths = Vec::new();
    inventory(&root, BASE, &mut paths)?;
    track(&root.join(BASE))?;
    // Watching an existing ancestor also detects an optional tree's creation.
    let mut watched = root.join(UNITS);
    while !watched
        .try_exists()
        .map_err(|error| source_error(UNITS, error))?
    {
        if !watched.pop() {
            return Err(io::Error::other("no ancestor for the unit source tree").into());
        }
    }
    track(&watched)?;
    writeln!(
        io::stdout(),
        "cargo::rustc-check-cfg=cfg(company_base_units)"
    )?;
    match fs::symlink_metadata(root.join(UNITS)) {
        Ok(_) => {
            inventory(&root, UNITS, &mut paths)?;
            writeln!(io::stdout(), "cargo::rustc-cfg=company_base_units")?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(source_error(UNITS, error).into()),
    }
    paths.sort();
    for required in [
        format!("{BASE}/index.yaml"),
        format!("{BASE}/_publication/company.yaml"),
    ] {
        fs::read(root.join(&required)).map_err(|error| source_error(&required, error))?;
    }

    for path in paths {
        fs::read(root.join(&path)).map_err(|error| source_error(&path, error))?;
    }
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_COMPANY_BASE_DIRECTORY={}",
        root.join(BASE).display()
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_COMPANY_BASE_UNIT_DIRECTORY={}",
        root.join(UNITS).display()
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_COMPANY_BASE_ROOT={BASE}"
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_COMPANY_BASE_UNITS={UNITS}"
    )?;

    let overview = root.join(OVERVIEW);
    fs::read_to_string(&overview).map_err(|error| source_error(OVERVIEW, error))?;
    track(&overview)?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_COMPANY_OVERVIEW={}",
        overview.display()
    )?;

    // The one authored generic reading guidance publication consumes; a
    // link in its place is no release asset.
    let reading = root.join(READING);
    if !fs::symlink_metadata(&reading)
        .map_err(|error| source_error(READING, error))?
        .is_file()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{READING}: release asset is not a regular file"),
        )
        .into());
    }
    fs::read_to_string(&reading).map_err(|error| source_error(READING, error))?;
    track(&reading)?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_KNOWLEDGE_READING={}",
        reading.display()
    )?;
    Ok(())
}

/// Release build identity (`project/instrukt/policy/deployment-authority`):
/// - unset or empty: development build (even on the release profile),
/// - `INSTRUKT_RELEASE_BUILD=1`: CI release automation on the release profile
///   without debug assertions (incompatible with `INSTRUKT_LOCAL_SHA`),
/// - `INSTRUKT_RELEASE_BUILD=local`: installed runner's verified local build
///   on the release profile without debug assertions, requiring a valid
///   `INSTRUKT_LOCAL_SHA` and `INSTRUKT_LOCAL_SOURCE_ROOT` matching a clean
///   detached Git materialization at that exact commit.
fn release_identity(
    root: &Path,
    source: &SourceIdentity,
    has_release_override: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    const RELEASE_BUILD: &str = "INSTRUKT_RELEASE_BUILD";
    const LOCAL_SOURCE_ROOT: &str = "INSTRUKT_LOCAL_SOURCE_ROOT";
    writeln!(
        io::stdout(),
        "cargo::rustc-check-cfg=cfg(instrukt_release_build)"
    )?;
    writeln!(io::stdout(), "cargo::rerun-if-env-changed={RELEASE_BUILD}")?;
    writeln!(
        io::stdout(),
        "cargo::rerun-if-env-changed={LOCAL_SOURCE_ROOT}"
    )?;

    let raw_intent = match env::var_os(RELEASE_BUILD) {
        None => None,
        Some(value) if value.is_empty() => None,
        Some(value) => Some(
            value
                .to_str()
                .ok_or_else(|| format!("{RELEASE_BUILD} must be valid UTF-8"))?
                .to_owned(),
        ),
    };
    let raw_source_root = match env::var_os(LOCAL_SOURCE_ROOT) {
        None => None,
        Some(value) if value.is_empty() => None,
        Some(value) => Some(
            value
                .to_str()
                .ok_or_else(|| format!("{LOCAL_SOURCE_ROOT} must be valid UTF-8"))?
                .to_owned(),
        ),
    };

    let Some(intent) = raw_intent.as_deref() else {
        if raw_source_root.is_some() {
            return Err(format!("{LOCAL_SOURCE_ROOT} requires {RELEASE_BUILD}=local").into());
        }
        if has_release_override && !matches!(source, SourceIdentity::Local(_)) {
            return Err(format!(
                "INSTRUKT_RELEASE_VERSION requires {RELEASE_BUILD}=1 outside local checkout builds"
            )
            .into());
        }
        return Ok(());
    };

    let profile = env::var("PROFILE").unwrap_or_default();
    if profile != "release" || env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some() {
        return Err(format!(
            "{RELEASE_BUILD}={intent} requires the release profile without debug assertions (got PROFILE={profile:?})"
        )
        .into());
    }

    match intent {
        "1" => {
            if matches!(source, SourceIdentity::Local(_)) {
                return Err(format!(
                    "{RELEASE_BUILD}=1 cannot be combined with INSTRUKT_LOCAL_SHA; local checkouts use development identity"
                )
                .into());
            }
            if raw_source_root.is_some() {
                return Err(format!(
                    "{LOCAL_SOURCE_ROOT} cannot be combined with {RELEASE_BUILD}=1"
                )
                .into());
            }
        }
        "local" => {
            let SourceIdentity::Local(expected_sha) = source else {
                return Err(format!(
                    "{RELEASE_BUILD}=local requires INSTRUKT_LOCAL_SHA without INSTRUKT_EDGE_SHA"
                )
                .into());
            };
            let Some(source_root) = raw_source_root.as_deref() else {
                return Err(format!(
                    "{RELEASE_BUILD}=local requires {LOCAL_SOURCE_ROOT} naming the clean source materialization"
                )
                .into());
            };
            verify_local_release_source(root, expected_sha, Path::new(source_root))?;
        }
        other => {
            return Err(format!(
                "invalid {RELEASE_BUILD} value `{other}`; leave it unset for development builds"
            )
            .into());
        }
    }

    writeln!(io::stdout(), "cargo::rustc-cfg=instrukt_release_build")?;
    Ok(())
}

fn verify_local_release_source(
    root: &Path,
    expected_sha: &str,
    expected_root: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    if !expected_root.is_absolute() {
        return Err("INSTRUKT_LOCAL_SOURCE_ROOT must be an absolute path".into());
    }
    let root_meta = fs::symlink_metadata(expected_root).map_err(|err| {
        format!(
            "cannot inspect INSTRUKT_LOCAL_SOURCE_ROOT {}: {err}",
            expected_root.display()
        )
    })?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(format!(
            "INSTRUKT_LOCAL_SOURCE_ROOT must be a regular directory: {}",
            expected_root.display()
        )
        .into());
    }
    let canonical_expected = fs::canonicalize(expected_root).map_err(|err| {
        format!(
            "cannot canonicalize INSTRUKT_LOCAL_SOURCE_ROOT {}: {err}",
            expected_root.display()
        )
    })?;
    let canonical_root = fs::canonicalize(root).map_err(|err| {
        format!(
            "cannot canonicalize workspace root {}: {err}",
            root.display()
        )
    })?;
    if canonical_expected != canonical_root {
        return Err(format!(
            "INSTRUKT_LOCAL_SOURCE_ROOT ({}) does not match workspace root ({})",
            canonical_expected.display(),
            canonical_root.display()
        )
        .into());
    }

    let toplevel_raw = run_clean_git(&canonical_root, &["rev-parse", "--show-toplevel"])?;
    let canonical_toplevel = fs::canonicalize(Path::new(&toplevel_raw))
        .map_err(|err| format!("cannot canonicalize git top-level {toplevel_raw}: {err}"))?;
    if canonical_toplevel != canonical_root {
        return Err(format!(
            "local release workspace root ({}) is not the git top-level ({})",
            canonical_root.display(),
            canonical_toplevel.display()
        )
        .into());
    }

    let head_symbolic = run_clean_git(
        &canonical_root,
        &["rev-parse", "--symbolic-full-name", "HEAD"],
    )?;
    if head_symbolic != "HEAD" {
        return Err(format!(
            "local release build requires a detached HEAD, found `{head_symbolic}`"
        )
        .into());
    }

    let head_commit = run_clean_git(&canonical_root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    if head_commit != expected_sha {
        return Err(format!(
            "local release HEAD ({head_commit}) does not match INSTRUKT_LOCAL_SHA ({expected_sha})"
        )
        .into());
    }

    let git_dir_raw = run_clean_git(&canonical_root, &["rev-parse", "--git-dir"])?;
    let git_dir = if Path::new(&git_dir_raw).is_absolute() {
        PathBuf::from(git_dir_raw)
    } else {
        canonical_root.join(git_dir_raw)
    };
    track(&git_dir.join("HEAD"))?;

    let status = run_clean_git(
        &canonical_root,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignored=matching",
        ],
    )?;
    if !status.is_empty() {
        return Err("local release source tree is not clean".into());
    }

    run_clean_git(&canonical_root, &["diff", "--quiet", "HEAD"])?;
    run_clean_git(&canonical_root, &["diff", "--cached", "--quiet", "HEAD"])?;
    Ok(())
}

// Invokes external `git` because Cargo build scripts avoid native Git library
// build-dependencies while still needing exact Git worktree, detached-HEAD,
// and status semantics for the local release-authority gate.
fn run_clean_git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
    let mut cmd = Command::new("git");
    for key in GIT_REPO_ENV {
        cmd.env_remove(key);
    }
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .current_dir(dir)
        .args(args);
    let output = cmd.output().map_err(|err| {
        format!(
            "failed to run git {:?} for local release check: {err}",
            args
        )
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "git {:?} failed during local release check ({}): {}",
            args,
            output.status,
            stderr.trim()
        )
        .into());
    }
    let mut stdout = String::from_utf8(output.stdout)
        .map_err(|_| format!("git {:?} produced non-UTF-8 output", args))?;
    while stdout.ends_with(['\n', '\r']) {
        stdout.pop();
    }
    Ok(stdout)
}

/// Compiled version identity: workspace SemVer (or validated
/// `INSTRUKT_RELEASE_VERSION`) on stable builds,
/// `<version>+edge.<sha12>` when `INSTRUKT_EDGE_SHA` is set, or
/// `<version>+local.<sha40>` when `INSTRUKT_LOCAL_SHA` is set.
/// Also emits `INSTRUKT_SOURCE_COMMIT` (40-char hex or empty) from
/// `INSTRUKT_LOCAL_SHA`, `INSTRUKT_EDGE_SHA`, or optional `INSTRUKT_SOURCE_SHA`.
fn build_version() -> Result<(SourceIdentity, bool), Box<dyn std::error::Error>> {
    const EDGE_SHA: &str = "INSTRUKT_EDGE_SHA";
    const LOCAL_SHA: &str = "INSTRUKT_LOCAL_SHA";
    const SOURCE_SHA: &str = "INSTRUKT_SOURCE_SHA";
    const RELEASE_VERSION: &str = "INSTRUKT_RELEASE_VERSION";
    writeln!(io::stdout(), "cargo::rerun-if-env-changed={EDGE_SHA}")?;
    writeln!(io::stdout(), "cargo::rerun-if-env-changed={LOCAL_SHA}")?;
    writeln!(io::stdout(), "cargo::rerun-if-env-changed={SOURCE_SHA}")?;
    writeln!(
        io::stdout(),
        "cargo::rerun-if-env-changed={RELEASE_VERSION}"
    )?;

    let pkg_version =
        env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_owned());
    let release_override = read_optional_release_version(RELEASE_VERSION, &pkg_version)?;
    let has_release_override = release_override.is_some();
    let version = release_override.unwrap_or(pkg_version);
    let edge = read_optional_sha(EDGE_SHA)?;
    let local = read_optional_sha(LOCAL_SHA)?;
    let explicit_source = read_optional_sha(SOURCE_SHA)?;

    let (source, reported, commit) = match (edge, local) {
        (Some(_), Some(_)) => {
            return Err(format!("{EDGE_SHA} and {LOCAL_SHA} cannot both be set").into());
        }
        (Some(sha), None) => {
            if let Some(src) = explicit_source.as_deref()
                && src != sha
            {
                return Err(
                    format!("{SOURCE_SHA} ({src}) does not match {EDGE_SHA} ({sha})").into(),
                );
            }
            let reported = format!("{version}+edge.{}", &sha[..12]);
            (SourceIdentity::Edge, reported, Some(sha))
        }
        (None, Some(sha)) => {
            if let Some(src) = explicit_source.as_deref()
                && src != sha
            {
                return Err(
                    format!("{SOURCE_SHA} ({src}) does not match {LOCAL_SHA} ({sha})").into(),
                );
            }
            let reported = format!("{version}+local.{sha}");
            (SourceIdentity::Local(sha.clone()), reported, Some(sha))
        }
        (None, None) => {
            if has_release_override && explicit_source.is_none() {
                return Err(
                    format!("{RELEASE_VERSION} for stable builds requires {SOURCE_SHA}").into(),
                );
            }
            (SourceIdentity::Stable, version, explicit_source)
        }
    };

    if reported.is_empty()
        || reported.len() > MAX_VERSION_WIDTH
        || !reported.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
    {
        return Err(format!(
            "compiled BUILD_VERSION `{reported}` exceeds {MAX_VERSION_WIDTH} printable ASCII characters"
        )
        .into());
    }

    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_BUILD_VERSION={reported}"
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_SOURCE_COMMIT={}",
        commit.as_deref().unwrap_or("")
    )?;
    Ok((source, has_release_override))
}

fn read_optional_release_version(
    name: &str,
    pkg_version: &str,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let raw = match env::var_os(name) {
        None => return Ok(None),
        Some(value) if value == OsStr::new("") => return Ok(None),
        Some(value) => value
            .to_str()
            .ok_or_else(|| format!("{name} must be valid UTF-8"))?
            .to_owned(),
    };
    let parsed = parse_canonical_semver(&raw).ok_or_else(|| {
        format!("{name} must be canonical stable SemVer `<major>.<minor>.<patch>` (got `{raw}`)")
    })?;
    let pkg = parse_canonical_semver(pkg_version).ok_or_else(|| {
        format!("CARGO_PKG_VERSION `{pkg_version}` is not canonical stable SemVer")
    })?;
    if parsed < pkg {
        return Err(format!(
            "{name} (`{raw}`) cannot be lower than workspace version `{pkg_version}`"
        )
        .into());
    }
    Ok(Some(raw))
}

fn parse_canonical_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let mut parts = raw.split('.');
    let major = parse_canonical_semver_part(parts.next()?)?;
    let minor = parse_canonical_semver_part(parts.next()?)?;
    let patch = parse_canonical_semver_part(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn parse_canonical_semver_part(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if part.len() > 1 && part.starts_with('0') {
        return None;
    }
    part.parse::<u64>().ok()
}

fn read_optional_sha(name: &str) -> Result<Option<String>, Box<dyn std::error::Error>> {
    match env::var_os(name) {
        None => Ok(None),
        Some(value) if value == OsStr::new("") => Ok(None),
        Some(value) => match value.to_str() {
            Some(sha) if is_commit_sha(sha) => Ok(Some(sha.to_owned())),
            Some(_) => Err(format!(
                "{name} must be empty or exactly 40 lowercase hexadecimal characters"
            )
            .into()),
            None => Err(format!("{name} must be valid UTF-8").into()),
        },
    }
}

fn is_commit_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn track(path: &Path) -> io::Result<()> {
    writeln!(io::stdout(), "cargo::rerun-if-changed={}", path.display())
}

fn source_error(path: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{path}: {error}"))
}

fn inventory(root: &Path, relative: &str, paths: &mut Vec<String>) -> io::Result<()> {
    if !fs::symlink_metadata(root.join(relative))
        .map_err(|error| source_error(relative, error))?
        .is_dir()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{relative}: release source is not a directory"),
        ));
    }
    let entries =
        fs::read_dir(root.join(relative)).map_err(|error| source_error(relative, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| source_error(relative, error))?;
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{relative}: non-UTF-8 asset path"),
            )
        })?;
        let path = format!("{relative}/{name}");
        let kind = entry
            .file_type()
            .map_err(|error| source_error(&path, error))?;
        if kind.is_dir() {
            inventory(root, &path, paths)?;
        } else if kind.is_file() {
            paths.push(path);
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{path}: release asset is not a regular file or directory"),
            ));
        }
    }
    Ok(())
}
