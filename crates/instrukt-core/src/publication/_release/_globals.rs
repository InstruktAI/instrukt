//! Global agent file state snapshot and fast drift/runtime-change verification
//! for release-carried platform documentation (`publication::_release`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::super::_agents::targets as agent_targets;
use super::super::_sync::GlobalWrite;
use super::super::PublicationError;
use crate::home::Home;
use crate::interfaces::ConfiguredInstance;

/// Cached digests of global-file rendering inputs and outputs recorded in
/// [`super::ReleaseRecord`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseGlobalState {
    pub inputs_digest: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<PathBuf, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub links: BTreeMap<PathBuf, PathBuf>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(bytes);
    hex::encode(hash.finalize())
}

fn read_optional_regular_file(path: &Path) -> Result<Option<Vec<u8>>, PublicationError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {
            std::fs::read(path)
                .map(Some)
                .map_err(|source| PublicationError::Io {
                    path: path.to_path_buf(),
                    source,
                })
        }
        Ok(_) => Ok(None),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(PublicationError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn compute_global_inputs_digest(
    home: &Home,
    index_bytes: &[u8],
) -> Result<String, PublicationError> {
    let mut hash = Sha256::new();
    hash.update(b"instrukt-release-globals-v1\n");
    hash.update((index_bytes.len() as u64).to_be_bytes());
    hash.update(index_bytes);
    let config_path = home.global_config();
    let config_bytes = read_optional_regular_file(&config_path)?.unwrap_or_default();
    hash.update((config_bytes.len() as u64).to_be_bytes());
    hash.update(&config_bytes);
    Ok(hex::encode(hash.finalize()))
}

pub(super) fn build_global_state(
    home: &Home,
    index_bytes: &[u8],
    instances: &[ConfiguredInstance],
    global: &[GlobalWrite],
    copies: &[(PathBuf, String)],
) -> Result<Option<ReleaseGlobalState>, PublicationError> {
    let targets = agent_targets(instances)?;
    let mut files = BTreeMap::new();
    for file in global {
        files.insert(file.path.clone(), sha256_hex(file.text.as_bytes()));
    }
    for (path, text) in copies {
        files.insert(path.clone(), sha256_hex(text.as_bytes()));
    }
    for target in &targets.files {
        if let Some(loading) = target.destination.loading {
            let settings_path = target.home.join(loading.settings);
            let Some(bytes) = read_optional_regular_file(&settings_path)? else {
                return Ok(None);
            };
            files.insert(settings_path, sha256_hex(&bytes));
        }
    }
    let mut links = BTreeMap::new();
    for link in &targets.links {
        links.insert(link.link.clone(), link.target.clone());
    }
    let inputs_digest = compute_global_inputs_digest(home, index_bytes)?;
    Ok(Some(ReleaseGlobalState {
        inputs_digest,
        files,
        links,
    }))
}

pub(super) fn global_state_is_current(
    home: &Home,
    state: &ReleaseGlobalState,
    instances: &[ConfiguredInstance],
) -> Result<bool, PublicationError> {
    let Some(index_bytes) = read_optional_regular_file(&home.index_file())? else {
        return Ok(false);
    };
    if compute_global_inputs_digest(home, &index_bytes)? != state.inputs_digest {
        return Ok(false);
    }
    let targets = agent_targets(instances)?;
    let mut expected_files = BTreeSet::new();
    for target in &targets.files {
        expected_files.insert(target.path());
        expected_files.insert(
            home.rendered_dir()
                .join(format!("{}.uncompressed.md", target.destination.cli)),
        );
        if let Some(loading) = target.destination.loading {
            expected_files.insert(target.home.join(loading.settings));
        }
    }
    if expected_files.len() != state.files.len()
        || !expected_files.iter().all(|p| state.files.contains_key(p))
    {
        return Ok(false);
    }
    for (path, expected_digest) in &state.files {
        let Some(actual) = read_optional_regular_file(path)? else {
            return Ok(false);
        };
        if sha256_hex(&actual) != *expected_digest {
            return Ok(false);
        }
    }
    let mut expected_links = BTreeMap::new();
    for link in &targets.links {
        expected_links.insert(link.link.clone(), link.target.clone());
    }
    if expected_links != state.links {
        return Ok(false);
    }
    for (link, target) in &state.links {
        let Ok(actual) = std::fs::read_link(link) else {
            return Ok(false);
        };
        if actual != *target {
            return Ok(false);
        }
    }
    Ok(true)
}
