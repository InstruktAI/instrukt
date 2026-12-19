//! Compile instrukt's own platform documentation (`docs/system/`, every
//! ordinary `docs/domain/<x>/` except `company-base`, and their matching
//! `docs/_compressed/` unit trees) for release publication
//! (`project/instrukt/spec/domain/publication`).

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const SYSTEM: &str = "docs/system";
const DOMAINS: &str = "docs/domain";
const COMPRESSED_SYSTEM: &str = "docs/_compressed/system";
const COMPRESSED_DOMAINS: &str = "docs/_compressed/domain";
const EXCLUDED_DOMAIN: &str = "company-base";

pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let root = manifest_dir.join("../..");

    let mut paths = Vec::new();
    inventory_dir(&root, SYSTEM, &mut paths)?;
    let has_compressed_system = track_optional_dir(&root, COMPRESSED_SYSTEM, &mut paths)?;

    let domains_dir = root.join(DOMAINS);
    if !fs::symlink_metadata(&domains_dir)
        .map_err(|error| source_error(DOMAINS, error))?
        .is_dir()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{DOMAINS}: platform docs root is not a directory"),
        )
        .into());
    }
    track(&domains_dir)?;

    let mut domains = Vec::new();
    for entry in fs::read_dir(&domains_dir).map_err(|error| source_error(DOMAINS, error))? {
        let entry = entry.map_err(|error| source_error(DOMAINS, error))?;
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{DOMAINS}: non-UTF-8 domain directory name"),
            )
        })?;
        let rel = format!("{DOMAINS}/{name}");
        let kind = entry
            .file_type()
            .map_err(|error| source_error(&rel, error))?;
        if !kind.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{rel}: expected a regular domain directory"),
            )
            .into());
        }
        if name == EXCLUDED_DOMAIN || name.starts_with('_') {
            continue;
        }
        domains.push(name.to_owned());
    }
    domains.sort();

    watch_existing_ancestor(&root, COMPRESSED_DOMAINS)?;
    let has_compressed_domains = match fs::symlink_metadata(root.join(COMPRESSED_DOMAINS)) {
        Ok(meta) if meta.is_dir() => {
            track(&root.join(COMPRESSED_DOMAINS))?;
            true
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{COMPRESSED_DOMAINS}: release unit tree is not a regular directory"),
            )
            .into());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(source_error(COMPRESSED_DOMAINS, error).into()),
    };
    for domain in &domains {
        inventory_dir(&root, &format!("{DOMAINS}/{domain}"), &mut paths)?;
        if has_compressed_domains {
            track_optional_dir(&root, &format!("{COMPRESSED_DOMAINS}/{domain}"), &mut paths)?;
        }
    }

    paths.sort();
    for path in &paths {
        let full = root.join(path);
        fs::read(&full).map_err(|error| source_error(path, error))?;
        track(&full)?;
    }

    writeln!(
        io::stdout(),
        "cargo::rustc-check-cfg=cfg(platform_compressed_system)"
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-check-cfg=cfg(platform_compressed_domains)"
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_PLATFORM_SYSTEM_DIR={}",
        root.join(SYSTEM).display()
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_PLATFORM_DOMAINS_DIR={}",
        root.join(DOMAINS).display()
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_PLATFORM_COMPRESSED_SYSTEM_DIR={}",
        root.join(COMPRESSED_SYSTEM).display()
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_PLATFORM_COMPRESSED_DOMAINS_DIR={}",
        root.join(COMPRESSED_DOMAINS).display()
    )?;
    if has_compressed_system {
        writeln!(io::stdout(), "cargo::rustc-cfg=platform_compressed_system")?;
    }
    if has_compressed_domains {
        writeln!(io::stdout(), "cargo::rustc-cfg=platform_compressed_domains")?;
    }
    Ok(())
}

fn track_optional_dir(root: &Path, relative: &str, paths: &mut Vec<String>) -> io::Result<bool> {
    watch_existing_ancestor(root, relative)?;
    match fs::symlink_metadata(root.join(relative)) {
        Ok(meta) if meta.is_dir() => {
            inventory_dir(root, relative, paths)?;
            Ok(true)
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{relative}: release unit tree is not a regular directory"),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(source_error(relative, error)),
    }
}

fn watch_existing_ancestor(root: &Path, relative: &str) -> io::Result<()> {
    let mut watched = root.join(relative);
    while !watched
        .try_exists()
        .map_err(|error| source_error(relative, error))?
    {
        if !watched.pop() {
            return Err(io::Error::other(format!(
                "{relative}: no existing ancestor to watch"
            )));
        }
    }
    track(&watched)
}

fn inventory_dir(root: &Path, relative: &str, paths: &mut Vec<String>) -> io::Result<()> {
    let dir = root.join(relative);
    if !fs::symlink_metadata(&dir)
        .map_err(|error| source_error(relative, error))?
        .is_dir()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{relative}: release source is not a directory"),
        ));
    }
    track(&dir)?;
    let mut entries: Vec<_> = fs::read_dir(&dir)
        .map_err(|error| source_error(relative, error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| source_error(relative, error))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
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
            inventory_dir(root, &path, paths)?;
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

fn track(path: &Path) -> io::Result<()> {
    writeln!(io::stdout(), "cargo::rerun-if-changed={}", path.display())
}

fn source_error(path: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{path}: {error}"))
}
