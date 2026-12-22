//! Compile instrukt's own platform documentation (`docs/system/`, every
//! ordinary `docs/domain/<x>/` except `company-base`, and their matching
//! `docs/_compressed/` unit trees) for release publication
//! (`project/instrukt/spec/domain/publication`).

use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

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
    let mut positions = BTreeSet::new();
    let mut host_positions = BTreeSet::new();
    let before_system = paths.len();
    inventory_dir(&root, SYSTEM, &mut paths)?;
    if paths.len() > before_system {
        positions.insert("system".to_owned());
    }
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
        let before = paths.len();
        inventory_dir(&root, &format!("{DOMAINS}/{domain}"), &mut paths)?;
        if paths.len() > before {
            positions.insert(domain.clone());
            let index_path = root.join(format!("{DOMAINS}/{domain}/index.yaml"));
            if index_path.is_file() {
                let text = fs::read_to_string(&index_path).map_err(|error| {
                    source_error(&format!("{DOMAINS}/{domain}/index.yaml"), error)
                })?;
                let parsed: serde_yaml_ng::Value =
                    serde_yaml_ng::from_str(&text).map_err(|err| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("{DOMAINS}/{domain}/index.yaml: {err}"),
                        )
                    })?;
                if parsed.get("publish").and_then(serde_yaml_ng::Value::as_str) == Some("host") {
                    host_positions.insert(domain.clone());
                }
            }
        }
        if has_compressed_domains {
            track_optional_dir(&root, &format!("{COMPRESSED_DOMAINS}/{domain}"), &mut paths)?;
        }
    }

    paths.sort();
    // Precompute the length-framed SHA-256 inventory digest at build time
    // (matching `instrukt_core::publication::_company_base::inventory_digest`)
    // so `instrukt install --check` and unchanged `instrukt install` perform
    // zero runtime hashing or file cloning.
    let mut hash = Sha256::new();
    for path in &paths {
        let full = root.join(path);
        let bytes = fs::read(&full).map_err(|error| source_error(path, error))?;
        hash.update((path.len() as u64).to_be_bytes());
        hash.update(path.as_bytes());
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(&bytes);
        track(&full)?;
    }
    let digest_bytes = hash.finalize();
    let mut digest = String::with_capacity(digest_bytes.len() * 2);
    for byte in digest_bytes {
        let _ = write!(digest, "{byte:02x}");
    }
    let joined_positions: String = positions.into_iter().collect::<Vec<_>>().join(",");
    let joined_host_positions: String = host_positions.into_iter().collect::<Vec<_>>().join(",");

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
        "cargo::rustc-env=INSTRUKT_PLATFORM_DOCS_DIGEST={digest}"
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_PLATFORM_DOCS_POSITIONS={joined_positions}"
    )?;
    writeln!(
        io::stdout(),
        "cargo::rustc-env=INSTRUKT_PLATFORM_DOCS_HOST_POSITIONS={joined_host_positions}"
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
