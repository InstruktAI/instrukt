//! Compile the release-authored sources owned by publication and configuration,
//! and the binary's build identity.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

const BASE: &str = "docs/domain/company-base";
const UNITS: &str = "docs/_compressed/domain/company-base";
const OVERVIEW: &str = "docs/_assets/company-home/company.md";
const READING: &str = "docs/_assets/publication/knowledge-reading.md";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    release_identity()?;
    build_version()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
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

/// Release build identity: `INSTRUKT_RELEASE_BUILD=1`, which only CI release
/// automation sets, on the release profile without debug assertions. Any
/// other request for it fails the build; without it the binary is a
/// development build.
fn release_identity() -> Result<(), Box<dyn std::error::Error>> {
    writeln!(
        io::stdout(),
        "cargo::rustc-check-cfg=cfg(instrukt_release_build)"
    )?;
    writeln!(
        io::stdout(),
        "cargo::rerun-if-env-changed=INSTRUKT_RELEASE_BUILD"
    )?;
    if env::var_os("INSTRUKT_RELEASE_BUILD").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return Ok(());
    }
    let profile = env::var("PROFILE").unwrap_or_default();
    if profile != "release" || env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some() {
        return Err(format!(
            "INSTRUKT_RELEASE_BUILD=1 requires the release profile without debug assertions (got PROFILE={profile:?})"
        )
        .into());
    }
    writeln!(io::stdout(), "cargo::rustc-cfg=instrukt_release_build")?;
    Ok(())
}

/// Compiled release version identity: workspace version on stable builds, or
/// `<version>+edge.<first 12 chars>` when `INSTRUKT_EDGE_SHA` is set to an
/// exact 40-character lowercase hexadecimal commit SHA.
fn build_version() -> Result<(), Box<dyn std::error::Error>> {
    const EDGE_SHA: &str = "INSTRUKT_EDGE_SHA";
    writeln!(io::stdout(), "cargo::rerun-if-env-changed={EDGE_SHA}")?;
    let version = env!("CARGO_PKG_VERSION");
    let reported = match env::var_os(EDGE_SHA) {
        None => version.to_owned(),
        Some(value) if value.is_empty() => version.to_owned(),
        Some(value) => match value.to_str().filter(|sha| is_commit_sha(sha)) {
            Some(sha) => format!("{version}+edge.{}", &sha[..12]),
            None => {
                return Err(format!(
                    "{EDGE_SHA} must be empty or exactly 40 lowercase hexadecimal characters"
                )
                .into());
            }
        },
    };
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_BUILD_VERSION={reported}"
    )?;
    Ok(())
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
