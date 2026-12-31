//! Symlink- and gitlink-refusing committed Git tree blob lookup
//! (`project/instrukt/spec/feature/company/mail-delivery`).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::_error::ConfigError;
use crate::git;
use crate::ids::CommitSha;

const LINK_MODE: &str = "120000";

/// What the remembered answers may occupy together.
const REMEMBERED_BYTES: usize = 4 * 1024 * 1024;

/// What a full commit id was found to hold at a path. That never changes, so
/// an answer is good for the life of the process: a runner admitting its
/// configuration on every wake asks git only for commits it has not read.
static REMEMBERED: Mutex<Remembered> = Mutex::new(Remembered::new(REMEMBERED_BYTES));

/// One path of one commit in one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    commit: CommitSha,
    path: String,
    repo_root: PathBuf,
}

/// Answers read by full commit id, the oldest dropped first once they
/// outgrow `limit`.
struct Remembered {
    /// The file's bytes, or `None` where the commit has no such path.
    answers: VecDeque<(Place, Option<Vec<u8>>)>,
    bytes: usize,
    limit: usize,
}

impl Remembered {
    const fn new(limit: usize) -> Self {
        Self {
            answers: VecDeque::new(),
            bytes: 0,
            limit,
        }
    }

    fn get(&self, place: &Place) -> Option<Option<Vec<u8>>> {
        self.answers
            .iter()
            .find(|(known, _)| known == place)
            .map(|(_, answer)| answer.clone())
    }

    fn keep(&mut self, place: Place, answer: Option<Vec<u8>>) {
        if self.get(&place).is_some() {
            return;
        }
        self.bytes += Self::size(&place, answer.as_ref());
        self.answers.push_back((place, answer));
        while self.bytes > self.limit
            && let Some((place, answer)) = self.answers.pop_front()
        {
            self.bytes -= Self::size(&place, answer.as_ref());
        }
    }

    fn size(place: &Place, answer: Option<&Vec<u8>>) -> usize {
        size_of::<(Place, Option<Vec<u8>>)>()
            + place.commit.as_str().len()
            + place.path.len()
            + place.repo_root.as_os_str().len()
            + answer.map_or(0, Vec::len)
    }
}

fn remembered() -> MutexGuard<'static, Remembered> {
    REMEMBERED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads a regular committed file at `relative_path` (POSIX `/`-separated,
/// no `.` or `..` components) from the exact commit `commit` in `repo_root`.
///
/// Walks every ancestor path component so a symlink (`120000`), gitlink
/// (`160000`), or non-directory ancestor fails closed instead of looking
/// absent. Returns `Ok(None)` only when the path (or a regular ancestor
/// directory) is genuinely absent from `commit`.
///
/// An answer for a full commit id is read once per process. A name that can
/// move, such as a branch, is read again each time, and so is a refusal.
pub fn committed_tree_blob(
    repo_root: &Path,
    commit: &str,
    relative_path: &str,
) -> Result<Option<Vec<u8>>, ConfigError> {
    let Ok(id) = CommitSha::parse(commit) else {
        return read_tree_blob(repo_root, commit, relative_path);
    };
    let place = Place {
        commit: id,
        path: relative_path.to_owned(),
        repo_root: repo_root.to_path_buf(),
    };
    if let Some(answer) = remembered().get(&place) {
        return Ok(answer);
    }
    let answer = read_tree_blob(repo_root, commit, relative_path)?;
    remembered().keep(place, answer.clone());
    Ok(answer)
}

/// Asks git for [`committed_tree_blob`]. Replacement refs are ignored: they
/// would let what an id holds change.
fn read_tree_blob(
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
        let listing = git::run_bytes(
            repo_root,
            [
                "--no-replace-objects",
                "ls-tree",
                "-z",
                commit,
                "--",
                &prefix,
            ],
        )?;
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
    let bytes = git::run_bytes(
        repo_root,
        ["--no-replace-objects", "cat-file", "blob", &object],
    )?;
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::{Place, Remembered};
    use crate::ids::CommitSha;

    fn place(digit: &str) -> Place {
        Place {
            commit: CommitSha::parse(&digit.repeat(40)).unwrap(),
            path: "instrukt.yaml".to_owned(),
            repo_root: "/repo".into(),
        }
    }

    #[test]
    fn remembered_answers_stay_within_their_limit_and_drop_the_oldest() {
        let file = Some(vec![0; 1000]);
        let mut remembered = Remembered::new(3 * Remembered::size(&place("a"), file.as_ref()) - 1);
        for commit in ["a", "b", "c"] {
            remembered.keep(place(commit), file.clone());
        }
        assert_eq!(remembered.get(&place("a")), None);
        assert_eq!(remembered.get(&place("b")), Some(file.clone()));
        assert_eq!(remembered.get(&place("c")), Some(file));

        remembered.keep(place("d"), Some(vec![0; 10_000]));
        assert_eq!(remembered.get(&place("d")), None);
        assert_eq!(remembered.bytes, 0);
    }
}
