//! Symlink- and gitlink-refusing committed Git tree blob lookup
//! (`project/instrukt/spec/feature/company/mail-delivery`).

use std::path::Path;

use super::_error::ConfigError;
use crate::git;

const LINK_MODE: &str = "120000";

/// Reads a regular committed file at `relative_path` (POSIX `/`-separated,
/// no `.` or `..` components) from the exact commit `commit` in `repo_root`.
///
/// Walks every ancestor path component so a symlink (`120000`), gitlink
/// (`160000`), or non-directory ancestor fails closed instead of looking
/// absent. Returns `Ok(None)` only when the path (or a regular ancestor
/// directory) is genuinely absent from `commit`.
pub fn committed_tree_blob(
    repo_root: &Path,
    commit: &str,
    relative_path: &str,
) -> Result<Option<Vec<u8>>, ConfigError> {
    let path = repo_root.join(relative_path);
    if commit.trim().is_empty()
        || relative_path.is_empty()
        || relative_path.starts_with('/')
        || relative_path.ends_with('/')
        || relative_path.contains('\\')
        || relative_path.contains('\0')
    {
        return Err(ConfigError::Read {
            path,
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("invalid committed tree path `{relative_path}`"),
            ),
        });
    }
    let components: Vec<&str> = relative_path.split('/').collect();
    if components
        .iter()
        .any(|c| c.is_empty() || *c == "." || *c == "..")
    {
        return Err(ConfigError::Read {
            path,
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("invalid committed tree path `{relative_path}`"),
            ),
        });
    }
    let mut prefix = String::new();
    let mut final_blob_object: Option<String> = None;
    for (idx, component) in components.iter().enumerate() {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(component);
        let is_last = idx + 1 == components.len();
        let listing = git::run_bytes(repo_root, ["ls-tree", "-z", commit, "--", &prefix])?;
        if listing.is_empty() {
            return Ok(None);
        }
        let mut matched: Option<(String, String, String)> = None;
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
            if entry_path != prefix {
                continue;
            }
            let mut parts = meta.split(' ');
            let (Some(mode), Some(kind), Some(object)) = (parts.next(), parts.next(), parts.next())
            else {
                return Err(ConfigError::Read {
                    path,
                    source: std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("malformed git ls-tree entry for `{prefix}`"),
                    ),
                });
            };
            matched = Some((mode.to_owned(), kind.to_owned(), object.to_owned()));
            break;
        }
        let Some((mode, kind, object)) = matched else {
            return Ok(None);
        };
        if mode == LINK_MODE {
            return Err(ConfigError::LinkedDocument {
                path: repo_root.join(&prefix),
            });
        }
        if is_last {
            if kind != "blob" || !matches!(mode.as_str(), "100644" | "100755") || object.is_empty()
            {
                return Err(ConfigError::Read {
                    path,
                    source: std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!(
                            "committed `{relative_path}` in `{commit}` is not a regular file (`{mode} {kind}`)"
                        ),
                    ),
                });
            }
            final_blob_object = Some(object);
        } else if kind != "tree" || mode != "040000" {
            return Err(ConfigError::Read {
                path: repo_root.join(&prefix),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "committed ancestor `{prefix}` in `{commit}` is not a regular directory (`{mode} {kind}`)"
                    ),
                ),
            });
        }
    }
    let Some(object) = final_blob_object else {
        return Ok(None);
    };
    let bytes = git::run_bytes(repo_root, ["cat-file", "blob", &object])?;
    Ok(Some(bytes))
}
