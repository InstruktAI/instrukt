//! The proposal store of a company's home: lock-free per-commit atomic JSON
//! files under `<company>/.instrukt/proposals/<commit_sha>.json`
//! (`project/instrukt/spec/domain/company`, Knowledge proposals extend this
//! boundary, State).
//!
//! Each commit has a unique content-addressed SHA, so concurrent committing
//! sessions across worktrees write distinct files with zero shared lock file
//! or SQLite database. Unmigrated legacy `.instrukt/knowledge-proposals.db`
//! stores fail closed on both reads and writes until `instrukt install` backs
//! them up and migrates their rows to per-commit JSON files.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::Permissions;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::state_db::rusqlite::OpenFlags;
use instrukt_runner::interfaces::ProposalStoreCondition;
use serde::{Deserialize, Serialize};

/// A legacy per-company SQLite knowledge-proposal store waiting for upgrade
/// migration into per-commit JSON files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LegacyProposalStore {
    pub company: ProjectSlug,
    pub db_path: Option<PathBuf>,
    pub legacy_files: Vec<PathBuf>,
}

const LEGACY_DB_NAME: &str = "knowledge-proposals.db";
const LEGACY_LOCK_NAME: &str = "knowledge-proposals.lock";

/// Typed failures of the lock-free per-commit proposal store and its legacy
/// SQLite migration boundary.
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
    #[error(
        "legacy knowledge-proposals database at {} must be migrated with `instrukt install`",
        path.display()
    )]
    LegacyDatabase { path: PathBuf },
    #[error(
        "cannot migrate legacy knowledge-proposals database at {}: {reason}",
        path.display()
    )]
    LegacyMigration { path: PathBuf, reason: String },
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

fn legacy_db_path(home: &Home, company: &ProjectSlug) -> PathBuf {
    dot_instrukt_dir(home, company).join(LEGACY_DB_NAME)
}

fn legacy_file_paths(home: &Home, company: &ProjectSlug) -> [PathBuf; 5] {
    let dir = dot_instrukt_dir(home, company);
    [
        dir.join(LEGACY_DB_NAME),
        dir.join(format!("{LEGACY_DB_NAME}-wal")),
        dir.join(format!("{LEGACY_DB_NAME}-shm")),
        dir.join(format!("{LEGACY_DB_NAME}-journal")),
        dir.join(LEGACY_LOCK_NAME),
    ]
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

fn check_legacy_db_absent(home: &Home, company: &ProjectSlug) -> Result<(), ProposalStoreError> {
    check_dot_instrukt(home, company)?;
    let db = legacy_db_path(home, company);
    if refuse_symlink(&db)?.is_some() {
        return Err(ProposalStoreError::LegacyDatabase { path: db });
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
/// Fails closed if an unmigrated legacy `knowledge-proposals.db` is present or
/// if any `*.json` file is a symlink, corrupt JSON, or mismatched with its
/// filename or company.
pub(super) fn read(
    home: &Home,
    company: &ProjectSlug,
) -> Result<BTreeMap<String, Recorded>, ProposalStoreError> {
    check_legacy_db_absent(home, company)?;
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
/// with `0o600` permissions inside `0o700` `proposals/`. Checks for an
/// unmigrated legacy `knowledge-proposals.db` FIRST and fails closed without
/// writing any JSON file.
pub(super) fn write_entry(home: &Home, entry: &Entry) -> Result<(), ProposalStoreError> {
    check_legacy_db_absent(home, &entry.company)?;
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
        Err(ProposalStoreError::LegacyDatabase { .. }) => ProposalStoreCondition::LegacyDatabase,
        Err(error) => ProposalStoreCondition::Unreadable(error.to_string()),
        Ok(_) if !fsx::dir_writable(&home.knowledge_proposals_dir(company)) => {
            ProposalStoreCondition::Unwritable
        }
        Ok(_) => ProposalStoreCondition::Usable,
    }
}

/// Discovers any company home holding legacy `knowledge-proposals.db`, its
/// SQLite sidecars, or `knowledge-proposals.lock`, refusing symlinks.
pub(super) fn pending_legacy_stores(
    home: &Home,
) -> Result<Vec<LegacyProposalStore>, ProposalStoreError> {
    let companies = instrukt_core::config::company_homes(home).map_err(|error| {
        ProposalStoreError::LegacyMigration {
            path: home.companies_dir(),
            reason: error.to_string(),
        }
    })?;
    let mut pending = Vec::new();
    for (company, _) in companies {
        check_dot_instrukt(home, &company)?;
        let mut legacy_files = Vec::new();
        let mut db_path = None;
        for path in legacy_file_paths(home, &company) {
            if refuse_symlink(&path)?.is_some() {
                if path.file_name() == Some(OsStr::new(LEGACY_DB_NAME)) {
                    db_path = Some(path.clone());
                }
                legacy_files.push(path);
            }
        }
        if !legacy_files.is_empty() {
            pending.push(LegacyProposalStore {
                company,
                db_path,
                legacy_files,
            });
        }
    }
    Ok(pending)
}

/// Migrates every row of `company`'s legacy `knowledge-proposals.db` into
/// lock-free per-commit JSON files (`skip_if_exists` for idempotent retry) and
/// removes the legacy DB, sidecar, and lock files only once every row succeeds.
pub(super) fn migrate_legacy_store(
    home: &Home,
    company: &ProjectSlug,
) -> Result<usize, ProposalStoreError> {
    check_dot_instrukt(home, company)?;
    let paths = legacy_file_paths(home, company);
    for path in &paths {
        refuse_symlink(path)?;
    }
    let db_path = legacy_db_path(home, company);
    let mut migrated = 0usize;
    if refuse_symlink(&db_path)?.is_some() {
        let conn = fsx::open_database(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|error| ProposalStoreError::LegacyMigration {
            path: db_path.clone(),
            reason: error.to_string(),
        })?;
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|error| ProposalStoreError::LegacyMigration {
                path: db_path.clone(),
                reason: error.to_string(),
            })?;
        if version > 1 {
            return Err(ProposalStoreError::LegacyMigration {
                path: db_path,
                reason: format!(
                    "legacy schema version {version} is newer than supported version 1"
                ),
            });
        }
        if version == 1 {
            let mut stmt = conn
                .prepare(
                    "SELECT company, commit_sha, branch, connector, conversation, session, \
                     speaker_identity, speaker_name, is_direct, recorded_at, admitted, cause \
                     FROM proposals",
                )
                .map_err(|error| ProposalStoreError::LegacyMigration {
                    path: db_path.clone(),
                    reason: error.to_string(),
                })?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<bool>>(8)?,
                        row.get::<_, String>(9)?,
                        row.get::<_, i64>(10)?,
                        row.get::<_, Option<String>>(11)?,
                    ))
                })
                .map_err(|error| ProposalStoreError::LegacyMigration {
                    path: db_path.clone(),
                    reason: error.to_string(),
                })?;
            for row in rows {
                let (
                    row_company,
                    commit_sha,
                    branch,
                    connector,
                    conversation,
                    session,
                    speaker_identity,
                    speaker_name,
                    is_direct,
                    recorded_at,
                    admitted,
                    cause,
                ) = row.map_err(|error| ProposalStoreError::LegacyMigration {
                    path: db_path.clone(),
                    reason: error.to_string(),
                })?;
                if row_company != company.as_str() {
                    return Err(ProposalStoreError::LegacyMigration {
                        path: db_path,
                        reason: format!(
                            "row company `{row_company}` does not match `{}`",
                            company.as_str()
                        ),
                    });
                }
                let commit = CommitSha::parse(&commit_sha).map_err(|error| {
                    ProposalStoreError::LegacyMigration {
                        path: db_path.clone(),
                        reason: format!("invalid commit_sha `{commit_sha}`: {error}"),
                    }
                })?;
                let asked = match admitted {
                    1 => Asked::Administrator {
                        identity: speaker_identity,
                        name: speaker_name.ok_or_else(|| ProposalStoreError::LegacyMigration {
                            path: db_path.clone(),
                            reason: format!("admitted row `{commit_sha}` is missing speaker_name"),
                        })?,
                        is_direct: is_direct.ok_or_else(|| {
                            ProposalStoreError::LegacyMigration {
                                path: db_path.clone(),
                                reason: format!("admitted row `{commit_sha}` is missing is_direct"),
                            }
                        })?,
                    },
                    0 => Asked::Unestablished {
                        cause: cause.ok_or_else(|| ProposalStoreError::LegacyMigration {
                            path: db_path.clone(),
                            reason: format!("unestablished row `{commit_sha}` is missing cause"),
                        })?,
                    },
                    other => {
                        return Err(ProposalStoreError::LegacyMigration {
                            path: db_path,
                            reason: format!(
                                "row `{commit_sha}` has invalid admitted value {other}"
                            ),
                        });
                    }
                };
                let stored = StoredEntry {
                    company: row_company,
                    commit_sha: commit.as_str().to_owned(),
                    branch,
                    connector,
                    conversation,
                    session,
                    recorded_at,
                    asked,
                };
                write_stored_entry(home, company, &commit, &stored, true)?;
                migrated += 1;
            }
        }
        drop(conn);
    }
    for path in &paths {
        if refuse_symlink(path)?.is_none() {
            continue;
        }
        match fsx::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(ProposalStoreError::Io {
                    path: path.clone(),
                    source,
                });
            }
        }
    }
    Ok(migrated)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY_V1: &str = r#"
CREATE TABLE proposals (
 company TEXT NOT NULL,
 commit_sha TEXT NOT NULL,
 branch TEXT,
 connector TEXT,
 conversation TEXT,
 session TEXT NOT NULL,
 speaker_identity TEXT,
 speaker_name TEXT,
 is_direct INTEGER,
 recorded_at TEXT NOT NULL,
 admitted INTEGER NOT NULL CHECK (admitted IN (0, 1)),
 cause TEXT,
 CHECK ((admitted = 1 AND cause IS NULL) OR (admitted = 0 AND cause IS NOT NULL)),
 PRIMARY KEY (company, commit_sha)
);
PRAGMA user_version = 1;
"#;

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
        assert!(!legacy_db_path(&home, &company).exists());
        assert!(
            !dot_instrukt_dir(&home, &company)
                .join(LEGACY_LOCK_NAME)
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

    #[test]
    fn unmigrated_legacy_database_fails_closed_on_both_read_and_write() {
        let (_dir, home) = temp_home();
        let company = acme();
        let db_path = legacy_db_path(&home, &company);
        fsx::create_dir_all(db_path.parent().unwrap()).unwrap();
        fsx::open_database(&db_path, OpenFlags::default())
            .unwrap()
            .execute_batch(LEGACY_V1)
            .unwrap();

        assert!(matches!(
            read(&home, &company),
            Err(ProposalStoreError::LegacyDatabase { .. })
        ));
        assert!(matches!(
            write_entry(
                &home,
                &sample_entry(
                    sha('a'),
                    Asked::Administrator {
                        identity: Some("U1".to_owned()),
                        name: "Ada".to_owned(),
                        is_direct: true,
                    },
                ),
            ),
            Err(ProposalStoreError::LegacyDatabase { .. })
        ));
        assert!(
            !home.knowledge_proposals_dir(&company).exists(),
            "refused write must not create proposals/ or mix legacy+JSON state"
        );
        assert_eq!(
            condition(&home, &company),
            ProposalStoreCondition::LegacyDatabase
        );
    }

    #[test]
    fn legacy_v1_database_migrates_losslessly() {
        let (_dir, home) = temp_home();
        let company = acme();
        let db_path = legacy_db_path(&home, &company);
        let lock_path = dot_instrukt_dir(&home, &company).join(LEGACY_LOCK_NAME);
        fsx::create_dir_all(db_path.parent().unwrap()).unwrap();

        let admin_sha = sha('1');
        let unest_sha = sha('2');
        let conn = fsx::open_database(&db_path, OpenFlags::default()).unwrap();
        conn.execute_batch(LEGACY_V1).unwrap();
        conn.execute(
            "INSERT INTO proposals VALUES ('acme', ?1, 'knowledge/a', 'slack', 'D1', 't3:s1', 'U1', 'Ada', 1, '2026-12-01T00:00:00Z', 1, NULL)",
            [admin_sha.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO proposals VALUES ('acme', ?1, 'knowledge/b', NULL, NULL, 't3:s2', NULL, NULL, NULL, '2026-12-01T00:01:00Z', 0, 'speaker timeout')",
            [unest_sha.as_str()],
        )
        .unwrap();
        drop(conn);
        fsx::write(&lock_path, b"").unwrap();

        let pending = pending_legacy_stores(&home).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].company, company);
        assert_eq!(pending[0].db_path.as_deref(), Some(db_path.as_path()));

        // Pre-seed one JSON file with distinct typed fields (no branch, non-direct)
        // to prove idempotent retry preserves existing SHA files without overwriting.
        let existing = home.knowledge_proposal_file(&company, &admin_sha);
        fsx::create_dir_all(existing.parent().unwrap()).unwrap();
        let pre_existing = StoredEntry {
            company: "acme".to_owned(),
            commit_sha: admin_sha.as_str().to_owned(),
            branch: None,
            connector: Some("slack".to_owned()),
            conversation: Some("D1".to_owned()),
            session: "t3:s1".to_owned(),
            recorded_at: "2026-12-01T00:00:00Z".to_owned(),
            asked: Asked::Administrator {
                identity: Some("U1".to_owned()),
                name: "Ada".to_owned(),
                is_direct: false,
            },
        };
        fsx::write(&existing, serde_json::to_vec(&pre_existing).unwrap()).unwrap();

        let count = migrate_legacy_store(&home, &company).unwrap();
        assert_eq!(count, 2);
        assert!(!db_path.exists());
        assert!(!lock_path.exists());

        let preserved: StoredEntry =
            serde_json::from_slice(&std::fs::read(&existing).unwrap()).unwrap();
        assert!(preserved.branch.is_none());
        assert!(matches!(
            preserved.asked,
            Asked::Administrator {
                is_direct: false,
                ..
            }
        ));

        let loaded = read(&home, &company).unwrap();
        assert_eq!(loaded.get(admin_sha.as_str()), Some(&Recorded::Proposal));
        assert!(matches!(
            loaded.get(unest_sha.as_str()),
            Some(Recorded::Unestablished(cause)) if !cause.is_empty()
        ));
        assert!(pending_legacy_stores(&home).unwrap().is_empty());
    }

    #[test]
    fn legacy_database_with_unknown_schema_version_fails_closed() {
        let (_dir, home) = temp_home();
        let company = acme();
        let db_path = legacy_db_path(&home, &company);
        fsx::create_dir_all(db_path.parent().unwrap()).unwrap();
        let conn = fsx::open_database(&db_path, OpenFlags::default()).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
        drop(conn);

        assert!(matches!(
            migrate_legacy_store(&home, &company),
            Err(ProposalStoreError::LegacyMigration { .. })
        ));
        assert!(db_path.exists());
    }
}
