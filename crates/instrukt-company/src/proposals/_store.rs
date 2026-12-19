//! The proposal store of a company's home: lock-free per-commit atomic JSON
//! files under `<company>/.instrukt/proposals/<commit_sha>.json`
//! (`project/instrukt/spec/domain/company`, Knowledge proposals extend this
//! boundary, State).
//!
//! Each commit has a unique content-addressed SHA, so concurrent committing
//! sessions across worktrees write distinct files with zero shared lock file
//! or SQLite database.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::Permissions;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::interfaces::ProposalStoreCondition;
use serde::{Deserialize, Serialize};

/// Typed failures of the lock-free per-commit proposal store.
#[derive(Debug, thiserror::Error)]
pub(super) enum ProposalStoreError {
    #[error("cannot access {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Fs(#[from] fsx::FsError),
    #[error("invalid knowledge-proposal JSON at {}: {source}", path.display())]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("refusing symbolic link at {}", path.display())]
    Symlink { path: PathBuf },
    #[error("invalid knowledge-proposal entry at {}: {reason}", path.display())]
    InvalidEntry { path: PathBuf, reason: String },
}

/// Who the recorded entry says asked for its commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Asked {
    /// An administrator of the company: their identity and name as the
    /// connector supplied them, and whether the turn was a direct message.
    Administrator {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        identity: Option<String>,
        name: String,
        is_direct: bool,
    },
    /// The speaker could not be established: why.
    Unestablished { cause: String },
}

/// One entry about to be recorded.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub company: ProjectSlug,
    pub commit: CommitSha,
    pub branch: Option<String>,
    pub connector: Option<String>,
    pub conversation: Option<String>,
    pub session: String,
    pub recorded_at: jiff::Timestamp,
    pub asked: Asked,
}

/// Persisted per-commit JSON representation under
/// `<company>/.instrukt/proposals/<commit_sha>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredEntry {
    company: String,
    commit_sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connector: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conversation: Option<String>,
    session: String,
    recorded_at: String,
    asked: Asked,
}

impl From<&Entry> for StoredEntry {
    fn from(entry: &Entry) -> Self {
        Self {
            company: entry.company.as_str().to_owned(),
            commit_sha: entry.commit.as_str().to_owned(),
            branch: entry.branch.clone(),
            connector: entry.connector.clone(),
            conversation: entry.conversation.clone(),
            session: entry.session.clone(),
            recorded_at: entry.recorded_at.to_string(),
            asked: entry.asked.clone(),
        }
    }
}

/// What the store records of one commit, as a lookup reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Recorded {
    /// An administrator's proposal.
    Proposal,
    /// An unestablished entry, with its cause.
    Unestablished(String),
}

fn dot_instrukt_dir(home: &Home, company: &ProjectSlug) -> PathBuf {
    home.company_dir(company).join(".instrukt")
}

fn refuse_symlink(path: &Path) -> Result<Option<std::fs::Metadata>, ProposalStoreError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(ProposalStoreError::Symlink {
            path: path.to_path_buf(),
        }),
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ProposalStoreError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn check_dot_instrukt(home: &Home, company: &ProjectSlug) -> Result<(), ProposalStoreError> {
    let dir = dot_instrukt_dir(home, company);
    if let Some(meta) = refuse_symlink(&dir)?
        && !meta.is_dir()
    {
        return Err(ProposalStoreError::InvalidEntry {
            path: dir,
            reason: "expected a directory".into(),
        });
    }
    Ok(())
}

fn ensure_owner_dir(path: &Path) -> Result<(), ProposalStoreError> {
    match refuse_symlink(path)? {
        Some(meta) if !meta.is_dir() => {
            return Err(ProposalStoreError::InvalidEntry {
                path: path.to_path_buf(),
                reason: "expected a directory".into(),
            });
        }
        Some(_) => {}
        None => {
            fsx::create_dir_all(path).map_err(|source| ProposalStoreError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        }
    }
    fsx::set_permissions(path, Permissions::from_mode(0o700)).map_err(|source| {
        ProposalStoreError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

fn write_stored_entry(
    home: &Home,
    company: &ProjectSlug,
    commit: &CommitSha,
    stored: &StoredEntry,
    skip_if_exists: bool,
) -> Result<(), ProposalStoreError> {
    check_dot_instrukt(home, company)?;
    let dir = home.knowledge_proposals_dir(company);
    ensure_owner_dir(&dir)?;
    let target = home.knowledge_proposal_file(company, commit);
    if let Some(meta) = refuse_symlink(&target)? {
        if !meta.is_file() {
            return Err(ProposalStoreError::InvalidEntry {
                path: target,
                reason: "expected a regular file".into(),
            });
        }
        if skip_if_exists {
            return Ok(());
        }
    }
    let bytes = serde_json::to_vec(stored).map_err(|source| ProposalStoreError::Json {
        path: target.clone(),
        source,
    })?;
    fsx::atomic_write_with_permissions(&target, &bytes, Permissions::from_mode(0o600))?;
    Ok(())
}

/// Every entry of `company`, by commit, read lock-free from
/// `<company>/.instrukt/proposals/*.json`; empty when no directory exists yet.
/// Fails closed if `.instrukt` or any `*.json` file is a symlink, corrupt JSON,
/// or mismatched with its filename or company.
pub(super) fn read(
    home: &Home,
    company: &ProjectSlug,
) -> Result<BTreeMap<String, Recorded>, ProposalStoreError> {
    check_dot_instrukt(home, company)?;
    let dir = home.knowledge_proposals_dir(company);
    let Some(meta) = refuse_symlink(&dir)? else {
        return Ok(BTreeMap::new());
    };
    if !meta.is_dir() {
        return Err(ProposalStoreError::InvalidEntry {
            path: dir,
            reason: "expected a directory".into(),
        });
    }
    let mut entries = BTreeMap::new();
    let dir_entries = std::fs::read_dir(&dir).map_err(|source| ProposalStoreError::Io {
        path: dir.clone(),
        source,
    })?;
    for item in dir_entries {
        let item = item.map_err(|source| ProposalStoreError::Io {
            path: dir.clone(),
            source,
        })?;
        let path = item.path();
        if path.extension() != Some(OsStr::new("json")) {
            continue;
        }
        let Some(meta) = refuse_symlink(&path)? else {
            continue;
        };
        if !meta.is_file() {
            return Err(ProposalStoreError::InvalidEntry {
                path,
                reason: "expected a regular file".into(),
            });
        }
        let stem = path.file_stem().and_then(OsStr::to_str).ok_or_else(|| {
            ProposalStoreError::InvalidEntry {
                path: path.clone(),
                reason: "non-UTF-8 proposal filename".into(),
            }
        })?;
        CommitSha::parse(stem).map_err(|error| ProposalStoreError::InvalidEntry {
            path: path.clone(),
            reason: format!("filename is not a valid commit SHA: {error}"),
        })?;
        let bytes = std::fs::read(&path).map_err(|source| ProposalStoreError::Io {
            path: path.clone(),
            source,
        })?;
        let stored: StoredEntry =
            serde_json::from_slice(&bytes).map_err(|source| ProposalStoreError::Json {
                path: path.clone(),
                source,
            })?;
        if stored.company != company.as_str() {
            return Err(ProposalStoreError::InvalidEntry {
                path,
                reason: format!(
                    "entry company `{}` does not match `{}`",
                    stored.company,
                    company.as_str()
                ),
            });
        }
        if stored.commit_sha != stem {
            let reason = format!(
                "entry commit_sha `{}` does not match filename `{stem}`",
                stored.commit_sha
            );
            return Err(ProposalStoreError::InvalidEntry { path, reason });
        }
        let recorded = match stored.asked {
            Asked::Administrator { .. } => Recorded::Proposal,
            Asked::Unestablished { cause } => Recorded::Unestablished(cause),
        };
        entries.insert(stem.to_owned(), recorded);
    }
    Ok(entries)
}

/// Atomically writes `entry` to `<company>/.instrukt/proposals/<commit_sha>.json`
/// with `0o600` permissions inside `0o700` `proposals/`.
pub(super) fn write_entry(home: &Home, entry: &Entry) -> Result<(), ProposalStoreError> {
    let stored = StoredEntry::from(entry);
    write_stored_entry(home, &entry.company, &entry.commit, &stored, false)
}

/// Lock-free retirement: unlinks each `<commit>.json` named by `retired`,
/// refusing symlinks and treating `ErrorKind::NotFound` as already retired.
pub(super) fn retire(
    home: &Home,
    company: &ProjectSlug,
    retired: &[String],
) -> Result<(), ProposalStoreError> {
    if retired.is_empty() {
        return Ok(());
    }
    check_dot_instrukt(home, company)?;
    let dir = home.knowledge_proposals_dir(company);
    if refuse_symlink(&dir)?.is_none() {
        return Ok(());
    }
    for commit_str in retired {
        let commit =
            CommitSha::parse(commit_str).map_err(|error| ProposalStoreError::InvalidEntry {
                path: dir.join(commit_str),
                reason: format!("invalid commit SHA for retirement: {error}"),
            })?;
        let path = home.knowledge_proposal_file(company, &commit);
        if refuse_symlink(&path)?.is_none() {
            continue;
        }
        match fsx::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(ProposalStoreError::Io { path, source }),
        }
    }
    Ok(())
}

/// Derives the condition of `company`'s proposal store without mutating disk.
pub(super) fn condition(home: &Home, company: &ProjectSlug) -> ProposalStoreCondition {
    match read(home, company) {
        Err(error) => ProposalStoreCondition::Unreadable(error.to_string()),
        Ok(_) if !fsx::dir_writable(&home.knowledge_proposals_dir(company)) => {
            ProposalStoreCondition::Unwritable
        }
        Ok(_) => ProposalStoreCondition::Usable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acme() -> ProjectSlug {
        ProjectSlug::parse("acme").unwrap()
    }

    fn sha(ch: char) -> CommitSha {
        CommitSha::parse(&ch.to_string().repeat(40)).unwrap()
    }

    fn temp_home() -> (tempfile::TempDir, Home) {
        let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        fsx::create_dir_all(home.company_dir(&acme())).unwrap();
        fsx::write(
            home.company_dir(&acme()).join("company.yaml"),
            format!(
                "schema_version: {}\ncompany: acme\n",
                instrukt_core::config::COMPANY_SCHEMA_VERSION
            ),
        )
        .unwrap();
        (dir, home)
    }

    fn sample_entry(commit: CommitSha, asked: Asked) -> Entry {
        Entry {
            company: acme(),
            commit,
            branch: Some("knowledge/pricing".to_owned()),
            connector: Some("slack".to_owned()),
            conversation: Some("D1".to_owned()),
            session: "t3:s1".to_owned(),
            recorded_at: "2026-12-01T00:00:00Z".parse().unwrap(),
            asked,
        }
    }

    #[test]
    fn atomic_json_round_trip_permissions_and_lock_free_retirement() {
        let (_dir, home) = temp_home();
        let company = acme();
        let admin_sha = sha('a');
        let unest_sha = sha('b');
        let missing_sha = sha('c');

        write_entry(
            &home,
            &sample_entry(
                admin_sha.clone(),
                Asked::Administrator {
                    identity: Some("U1".to_owned()),
                    name: "Ada".to_owned(),
                    is_direct: true,
                },
            ),
        )
        .unwrap();
        write_entry(
            &home,
            &sample_entry(
                unest_sha.clone(),
                Asked::Unestablished {
                    cause: "runtime offline".to_owned(),
                },
            ),
        )
        .unwrap();

        let dir_mode = std::fs::metadata(home.knowledge_proposals_dir(&company))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let file_mode = std::fs::metadata(home.knowledge_proposal_file(&company, &admin_sha))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);
        assert!(
            !dot_instrukt_dir(&home, &company)
                .join("knowledge-proposals.db")
                .exists()
        );
        assert!(
            !dot_instrukt_dir(&home, &company)
                .join("knowledge-proposals.lock")
                .exists()
        );

        // Transient non-.json temp files are ignored by readers.
        fsx::write(
            home.knowledge_proposals_dir(&company).join(".tmp12345"),
            b"partial",
        )
        .unwrap();

        let entries = read(&home, &company).unwrap();
        assert_eq!(entries.get(admin_sha.as_str()), Some(&Recorded::Proposal));
        assert!(matches!(
            entries.get(unest_sha.as_str()),
            Some(Recorded::Unestablished(cause)) if !cause.is_empty()
        ));
        assert_eq!(condition(&home, &company), ProposalStoreCondition::Usable);

        retire(
            &home,
            &company,
            &[
                admin_sha.as_str().to_owned(),
                missing_sha.as_str().to_owned(),
            ],
        )
        .unwrap();
        let after = read(&home, &company).unwrap();
        assert!(!after.contains_key(admin_sha.as_str()));
        assert!(matches!(
            after.get(unest_sha.as_str()),
            Some(Recorded::Unestablished(cause)) if !cause.is_empty()
        ));
    }

    #[test]
    fn corrupt_json_proposal_file_fails_closed() {
        let (_dir, home) = temp_home();
        let company = acme();
        fsx::create_dir_all(home.knowledge_proposals_dir(&company)).unwrap();
        let bad_path = home.knowledge_proposal_file(&company, &sha('d'));
        fsx::write(&bad_path, b"{not json").unwrap();

        assert!(matches!(
            read(&home, &company),
            Err(ProposalStoreError::Json { .. })
        ));
        assert!(matches!(
            condition(&home, &company),
            ProposalStoreCondition::Unreadable(_)
        ));
    }

    #[test]
    fn mismatched_commit_sha_proposal_file_fails_closed() {
        let (_dir, home) = temp_home();
        let company = acme();
        fsx::create_dir_all(home.knowledge_proposals_dir(&company)).unwrap();
        let mismatch_path = home.knowledge_proposal_file(&company, &sha('e'));
        let wrong = StoredEntry::from(&sample_entry(
            sha('f'),
            Asked::Unestablished {
                cause: "x".to_owned(),
            },
        ));
        fsx::write(&mismatch_path, serde_json::to_vec(&wrong).unwrap()).unwrap();

        assert!(matches!(
            read(&home, &company),
            Err(ProposalStoreError::InvalidEntry { .. })
        ));
    }

    #[test]
    fn symlinked_proposal_file_fails_closed() {
        let (_dir, home) = temp_home();
        let company = acme();
        fsx::create_dir_all(home.knowledge_proposals_dir(&company)).unwrap();
        let outside = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let external = outside.path().join("target.json");
        fsx::write(&external, b"{}").unwrap();
        let link = home.knowledge_proposal_file(&company, &sha('1'));
        fsx::symlink(&external, &link).unwrap();

        assert!(matches!(
            read(&home, &company),
            Err(ProposalStoreError::Symlink { .. })
        ));
    }
}
