//! Authoritative review evidence in `state/instrukt.db`
//! (`github-apps`, Review evidence storage; `state-database`, Review evidence
//! tables): `review_settlements`, `review_versions`, `review_exemptions`, and
//! `review_derived_approvals`, written in short WAL transactions under
//! `state/writer.lock` with zero Git/GitHub/runtime I/O inside transactions.
//! Readers take no lock.

use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef};
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, Transaction, params};
use instrukt_core::state_db::{Store, StoreDb};
use jiff::Timestamp;

use super::{Moment, ReviewError, Standing, Verdict, Version, refused};
use crate::evidence::ContentDigest;

/// Refuses review reads or writes while an unmigrated legacy `state/review.db`
/// still exists on disk (covering review-only homes with no `state/instrukt.db`
/// yet), directing the caller to `instrukt install`.
fn ensure_no_legacy_review_db(home: &Home) -> Result<(), ReviewError> {
    let legacy = home.state_dir().join("review.db");
    match std::fs::symlink_metadata(&legacy) {
        Ok(_) => Err(refused(format!(
            "legacy review store {} still exists; run `instrukt install` to back up and migrate it into state/instrukt.db",
            legacy.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ReviewError::Record(format!(
            "cannot inspect legacy review store {}: {error}",
            legacy.display()
        ))),
    }
}

/// Takes `state/writer.lock` and opens `state/instrukt.db` for writing; the
/// lock is held for as long as the handle lives.
pub(super) fn open(home: &Home) -> Result<StoreDb, ReviewError> {
    ensure_no_legacy_review_db(home)?;
    Ok(StoreDb::open(&Store::state(home))?)
}

/// Opens `state/instrukt.db` for reading without its lock, with `home`'s store
/// access; `None` when it holds nothing yet. An older store is refused,
/// directing to `instrukt install`.
pub(super) fn reader(home: &Home) -> Result<Option<Connection>, ReviewError> {
    ensure_no_legacy_review_db(home)?;
    Ok(Store::state(home).read(home.opening().store_access())?)
}

/// What this computer holds of a commit's head verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Held {
    /// No verdict of the commit stands or was handed off here.
    Nothing,
    /// A verdict stands here, with its current version.
    Stands {
        settlement: i64,
        current: Box<Version>,
    },
    /// The verdict that stood here was handed off by an export.
    HandedOff { export: String },
}

/// A derived approval: one the tick recorded, or one an import brought.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    pub candidate: CommitSha,
    pub canonical: String,
    pub coverage: String,
    pub name: ContentDigest,
    pub moment: Moment,
    /// When the tick recorded it, or when an import brought it.
    pub recorded_at: Timestamp,
    /// When the tick withdrew it, with the commit found uncovered.
    pub withdrawn: Option<(Timestamp, String)>,
    /// An import brought it rather than this computer's tick.
    pub imported: bool,
}

fn version(row: &instrukt_core::state_db::rusqlite::Row<'_>) -> Result<Version, ReviewError> {
    version_at(row, 0)
}

/// The version whose columns start at `first` in `row`.
fn version_at(
    row: &instrukt_core::state_db::rusqlite::Row<'_>,
    first: usize,
) -> Result<Version, ReviewError> {
    let text = |at: usize| row.get::<_, String>(first + at);
    let record = |what: &str| ReviewError::Record(what.to_owned());
    Ok(Version {
        number: row.get(first)?,
        verdict: Verdict::parse(&text(1)?).ok_or_else(|| record("verdict"))?,
        name: ContentDigest::new(text(2)?),
        report: text(3)?,
        reviewer: SessionRef::parse(&text(4)?).map_err(|_| record("reviewer"))?,
        entered_by: row
            .get::<_, Option<String>>(first + 5)?
            .map(|s| SessionRef::parse(&s).map_err(|_| record("entering session")))
            .transpose()?,
        base: CommitSha::parse(&text(6)?).map_err(|_| record("base"))?,
        base_on_canonical: row.get(first + 7)?,
        request: row.get(first + 8)?,
        unattributed: serde_json::from_str::<Vec<String>>(&text(9)?)
            .map_err(|_| record("unattributed commits"))?
            .iter()
            .map(|sha| CommitSha::parse(sha).map_err(|_| record("unattributed commit")))
            .collect::<Result<_, _>>()?,
        moment: Moment::parse(&text(10)?).ok_or_else(|| record("moment"))?,
        recorded_at: text(11)?.parse().map_err(|_| record("recorded_at"))?,
        recorded_on: text(12)?,
    })
}

const VERSION_COLUMNS: &str = "number, verdict, name, report, reviewer, entered_by, base, base_on_canonical, request, unattributed, moment, recorded_at, recorded_on";

/// What `conn` holds of `head`'s verdict in `project`.
pub(super) fn held(
    conn: &Connection,
    project: &ProjectSlug,
    head: &CommitSha,
) -> Result<Held, ReviewError> {
    let standing: Option<i64> = conn
        .query_row(
            "SELECT id FROM review_settlements WHERE project=?1 AND commit_id=?2 AND standing='stands'",
            params![project.as_str(), head.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(settlement) = standing {
        let current = conn.query_row(
            &format!("SELECT {VERSION_COLUMNS} FROM review_versions WHERE settlement_id=?1 ORDER BY number DESC LIMIT 1"),
            params![settlement],
            |row| Ok(version(row)),
        )??;
        return Ok(Held::Stands {
            settlement,
            current: Box::new(current),
        });
    }
    let handed: Option<Option<String>> = conn
        .query_row(
            "SELECT cause FROM review_settlements WHERE project=?1 AND commit_id=?2 AND standing='handed_off' ORDER BY id DESC LIMIT 1",
            params![project.as_str(), head.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(match handed {
        Some(export) => Held::HandedOff {
            export: export.unwrap_or_default(),
        },
        None => Held::Nothing,
    })
}

/// The current version of every head verdict that stands here in
/// `project`, with its commit.
pub(super) fn standing(
    conn: &Connection,
    project: &ProjectSlug,
) -> Result<Vec<(CommitSha, Version)>, ReviewError> {
    let mut statement = conn.prepare(&format!(
        "SELECT s.commit_id, {} FROM review_settlements s JOIN review_versions v ON v.settlement_id = s.id
         WHERE s.project=?1 AND s.standing='stands'
           AND v.number = (SELECT MAX(w.number) FROM review_versions w WHERE w.settlement_id = s.id)",
        VERSION_COLUMNS
            .split(", ")
            .map(|column| format!("v.{column}"))
            .collect::<Vec<_>>()
            .join(", ")
    ))?;
    let rows = statement
        .query_map(params![project.as_str()], |row| {
            Ok((row.get::<_, String>(0)?, version_at(row, 1)))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|(head, version)| {
            Ok((
                CommitSha::parse(&head).map_err(|_| ReviewError::Record("head".into()))?,
                version?,
            ))
        })
        .collect()
}

/// Every settlement of `head` in `project` with its versions, oldest first.
pub(super) fn settlements(
    conn: &Connection,
    project: &ProjectSlug,
    head: &CommitSha,
) -> Result<Vec<super::Settlement>, ReviewError> {
    let mut statement = conn.prepare(
        "SELECT id, standing, cause, changed_at FROM review_settlements WHERE project=?1 AND commit_id=?2 ORDER BY id",
    )?;
    let rows = statement
        .query_map(params![project.as_str(), head.as_str()], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut found = Vec::new();
    for (id, standing, cause, changed_at) in rows {
        let mut versions = conn.prepare(&format!(
            "SELECT {VERSION_COLUMNS} FROM review_versions WHERE settlement_id=?1 ORDER BY number"
        ))?;
        let versions = versions
            .query_map(params![id], |row| Ok(version(row)))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        found.push(super::Settlement {
            standing: Standing::parse(&standing)
                .ok_or_else(|| ReviewError::Record("standing".into()))?,
            cause,
            changed_at: changed_at
                .parse()
                .map_err(|_| ReviewError::Record("changed_at".into()))?,
            versions,
        });
    }
    Ok(found)
}

/// Starts a standing settlement of `head`; returns its id.
pub(super) fn settle(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    head: &CommitSha,
    now: Timestamp,
) -> Result<i64, ReviewError> {
    tx.execute(
        "INSERT INTO review_settlements (project, commit_id, standing, changed_at) VALUES (?1, ?2, 'stands', ?3)",
        params![project.as_str(), head.as_str(), now.to_string()],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Adds `version` to settlement `settlement`.
pub(super) fn add_version(
    tx: &Transaction<'_>,
    settlement: i64,
    version: &Version,
) -> Result<(), ReviewError> {
    tx.execute(
        &format!("INSERT INTO review_versions (settlement_id, {VERSION_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"),
        params![
            settlement,
            version.number,
            version.verdict.as_str(),
            version.name.as_str(),
            version.report,
            version.reviewer.to_string(),
            version.entered_by.as_ref().map(ToString::to_string),
            version.base.as_str(),
            version.base_on_canonical,
            version.request,
            serde_json::to_string(
                &version
                    .unattributed
                    .iter()
                    .map(CommitSha::as_str)
                    .collect::<Vec<_>>()
            )
            .map_err(|e| ReviewError::Record(e.to_string()))?,
            version.moment.text(),
            version.recorded_at.to_string(),
            version.recorded_on,
        ],
    )?;
    Ok(())
}

/// Hands off every verdict that stands here in `project` to the export
/// `export`.
pub(super) fn hand_off(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    export: &str,
    now: Timestamp,
) -> Result<usize, ReviewError> {
    Ok(tx.execute(
        "UPDATE review_settlements SET standing='handed_off', cause=?2, changed_at=?3 WHERE project=?1 AND standing='stands'",
        params![project.as_str(), format!("export {export}"), now.to_string()],
    )?)
}

/// Sets settlement `settlement` aside, with the import that did it.
pub(super) fn set_aside(
    tx: &Transaction<'_>,
    settlement: i64,
    cause: &str,
    now: Timestamp,
) -> Result<(), ReviewError> {
    tx.execute(
        "UPDATE review_settlements SET standing='set_aside', cause=?2, changed_at=?3 WHERE id=?1",
        params![settlement, cause, now.to_string()],
    )?;
    Ok(())
}

/// Starts a settlement of `head` that an import set aside on arrival.
pub(super) fn arrive_set_aside(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    head: &CommitSha,
    cause: &str,
    now: Timestamp,
) -> Result<i64, ReviewError> {
    tx.execute(
        "INSERT INTO review_settlements (project, commit_id, standing, cause, changed_at) VALUES (?1, ?2, 'set_aside', ?3, ?4)",
        params![project.as_str(), head.as_str(), cause, now.to_string()],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Whether an import already set aside a verdict of `head` named `name`.
pub(super) fn set_aside_named(
    conn: &Connection,
    project: &ProjectSlug,
    head: &CommitSha,
    name: &str,
) -> Result<bool, ReviewError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM review_settlements s JOIN review_versions v ON v.settlement_id = s.id
         WHERE s.project=?1 AND s.commit_id=?2 AND s.standing='set_aside' AND v.name=?3)",
        params![project.as_str(), head.as_str(), name],
        |row| row.get(0),
    )?)
}

/// Gives version `number` of settlement `settlement` the moment `moment`.
pub(super) fn move_moment(
    tx: &Transaction<'_>,
    settlement: i64,
    number: u64,
    moment: Moment,
) -> Result<(), ReviewError> {
    tx.execute(
        "UPDATE review_versions SET moment=?3 WHERE settlement_id=?1 AND number=?2",
        params![settlement, number, moment.text()],
    )?;
    Ok(())
}

/// Every exemption of `project`.
pub(super) fn exemptions(
    conn: &Connection,
    project: &ProjectSlug,
) -> Result<Vec<super::Exemption>, ReviewError> {
    let mut statement = conn
        .prepare("SELECT commit_id FROM review_exemptions WHERE project=?1 ORDER BY commit_id")?;
    let commits = statement
        .query_map(params![project.as_str()], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut found = Vec::new();
    for commit in commits {
        let commit = CommitSha::parse(&commit).map_err(|_| ReviewError::Record("commit".into()))?;
        found.extend(exemption(conn, project, &commit)?);
    }
    Ok(found)
}

/// Keeps a derived approval an import brought, unless one is already held for
/// its candidate.
pub(super) fn import_approval(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    approval: &Derived,
) -> Result<(), ReviewError> {
    tx.execute(
        "INSERT INTO review_derived_approvals
         (project, candidate, canonical, coverage, name, moment, recorded_at, withdrawn_at, uncovered, imported)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, NULL, 1)
         ON CONFLICT (project, candidate) DO NOTHING",
        params![
            project.as_str(),
            approval.candidate.as_str(),
            approval.canonical,
            approval.coverage,
            approval.name.as_str(),
            approval.moment.text(),
            approval.recorded_at.to_string(),
        ],
    )?;
    Ok(())
}

fn derived_bad(what: &str) -> ReviewError {
    ReviewError::Record(format!("derived approval's {what}"))
}

/// The derived approval of `candidate`, withdrawn or not.
pub(super) fn derived_of(
    conn: &Connection,
    project: &ProjectSlug,
    candidate: &CommitSha,
) -> Result<Option<Derived>, ReviewError> {
    let row = conn
        .query_row(
            "SELECT canonical, coverage, name, moment, recorded_at, withdrawn_at, uncovered, imported
             FROM review_derived_approvals WHERE project=?1 AND candidate=?2",
            params![project.as_str(), candidate.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, bool>(7)?,
                ))
            },
        )
        .optional()?;
    row.map(
        |(canonical, coverage, name, moment, at, withdrawn, uncovered, imported)| {
            Ok(Derived {
                candidate: candidate.clone(),
                canonical,
                coverage,
                name: ContentDigest::new(name),
                moment: Moment::parse(&moment).ok_or_else(|| derived_bad("moment"))?,
                recorded_at: at.parse().map_err(|_| derived_bad("time"))?,
                withdrawn: withdrawn
                    .map(|at| {
                        Ok::<_, ReviewError>((
                            at.parse().map_err(|_| derived_bad("time"))?,
                            uncovered.unwrap_or_default(),
                        ))
                    })
                    .transpose()?,
                imported,
            })
        },
    )
    .transpose()
}

/// Records `derived` as the candidate's derived approval, replacing one
/// recorded earlier.
pub(super) fn record_derived(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    derived: &Derived,
) -> Result<(), ReviewError> {
    tx.execute(
        "INSERT INTO review_derived_approvals
         (project, candidate, canonical, coverage, name, moment, recorded_at, withdrawn_at, uncovered, imported)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, NULL, 0)
         ON CONFLICT (project, candidate) DO UPDATE SET
           canonical=excluded.canonical, coverage=excluded.coverage,
           name=excluded.name, moment=excluded.moment, recorded_at=excluded.recorded_at,
           withdrawn_at=NULL, uncovered=NULL, imported=0",
        params![
            project.as_str(),
            derived.candidate.as_str(),
            derived.canonical,
            derived.coverage,
            derived.name.as_str(),
            derived.moment.text(),
            derived.recorded_at.to_string(),
        ],
    )?;
    Ok(())
}

/// Withdraws `approval`, with the commit found uncovered.
pub(super) fn withdraw(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    approval: &Derived,
    uncovered: &CommitSha,
    now: Timestamp,
) -> Result<(), ReviewError> {
    tx.execute(
        "INSERT INTO review_derived_approvals
         (project, candidate, canonical, coverage, name, moment, recorded_at, withdrawn_at, uncovered, imported)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (project, candidate) DO UPDATE SET
           withdrawn_at=excluded.withdrawn_at, uncovered=excluded.uncovered
         WHERE withdrawn_at IS NULL",
        params![
            project.as_str(),
            approval.candidate.as_str(),
            approval.canonical,
            approval.coverage,
            approval.name.as_str(),
            approval.moment.text(),
            approval.recorded_at.to_string(),
            now.to_string(),
            uncovered.as_str(),
            approval.imported,
        ],
    )?;
    Ok(())
}

/// Every derived approval of `project` that was not withdrawn.
pub(super) fn standing_derived(
    conn: &Connection,
    project: &ProjectSlug,
) -> Result<Vec<Derived>, ReviewError> {
    let mut statement = conn.prepare(
        "SELECT candidate FROM review_derived_approvals
         WHERE project=?1 AND withdrawn_at IS NULL ORDER BY candidate",
    )?;
    let candidates = statement
        .query_map(params![project.as_str()], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut found = Vec::new();
    for candidate in candidates {
        let candidate = CommitSha::parse(&candidate).map_err(|_| derived_bad("candidate"))?;
        found.extend(derived_of(conn, project, &candidate)?);
    }
    Ok(found)
}

/// Retires withdrawn derived approvals older than `cutoff` and standing
/// derived approvals older than `cutoff` whose candidate is not in `current`.
pub(super) fn retire_derived(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    cutoff: Timestamp,
    current: &[CommitSha],
) -> Result<(), ReviewError> {
    let keep = serde_json::to_string(&current.iter().map(CommitSha::as_str).collect::<Vec<_>>())
        .map_err(|e| ReviewError::Record(e.to_string()))?;
    let cutoff = cutoff.to_string();
    tx.execute(
        "DELETE FROM review_derived_approvals
         WHERE project=?1 AND (withdrawn_at < ?2
          OR (withdrawn_at IS NULL AND recorded_at < ?2
              AND candidate NOT IN (SELECT value FROM json_each(?3))))",
        params![project.as_str(), cutoff, keep],
    )?;
    Ok(())
}

/// `commit`'s exemption in `project`, when one is held.
pub(super) fn exemption(
    conn: &Connection,
    project: &ProjectSlug,
    commit: &CommitSha,
) -> Result<Option<super::Exemption>, ReviewError> {
    let row = conn
        .query_row(
            "SELECT basis, declared_by, names_session, recorded_at, recorded_on FROM review_exemptions WHERE project=?1 AND commit_id=?2",
            params![project.as_str(), commit.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    row.map(
        |(basis, declared_by, names_session, recorded_at, recorded_on)| {
            Ok(super::Exemption {
                commit: commit.clone(),
                basis,
                declared_by: declared_by
                    .map(|s| {
                        SessionRef::parse(&s).map_err(|_| ReviewError::Record("declared_by".into()))
                    })
                    .transpose()?,
                names_session,
                recorded_at: recorded_at
                    .parse()
                    .map_err(|_| ReviewError::Record("recorded_at".into()))?,
                recorded_on,
            })
        },
    )
    .transpose()
}

/// Records `exemption` for `project`.
pub(super) fn exempt(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    exemption: &super::Exemption,
) -> Result<(), ReviewError> {
    tx.execute(
        "INSERT INTO review_exemptions (project, commit_id, basis, declared_by, names_session, recorded_at, recorded_on) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            project.as_str(),
            exemption.commit.as_str(),
            exemption.basis,
            exemption.declared_by.as_ref().map(ToString::to_string),
            exemption.names_session,
            exemption.recorded_at.to_string(),
            exemption.recorded_on,
        ],
    )?;
    Ok(())
}

/// What git shows to be history among the evidence aged past the retention
/// period.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Aged {
    /// Commits the canonical branch contains: all their evidence is history.
    pub contained: Vec<(ProjectSlug, CommitSha)>,
    /// Commits no branch of the project reaches any more: their exemptions
    /// and imported derived approvals are history. A head verdict that
    /// stands stays current, since the status GitHub keeps admits the
    /// commit wherever it is proposed again.
    pub unreached: Vec<(ProjectSlug, CommitSha)>,
}

/// Retires the history older than `cutoff` that this store alone shows to
/// be history: replaced versions of a standing verdict, and verdicts an
/// export handed off or an import set aside. What only git can show to be
/// history is retired for the commits `aged` names.
pub(super) fn retire(
    tx: &Transaction<'_>,
    cutoff: Timestamp,
    aged: &Aged,
) -> Result<(), ReviewError> {
    let cutoff = cutoff.to_string();
    tx.execute(
        "DELETE FROM review_versions WHERE recorded_at < ?1 AND number < (SELECT MAX(v.number) FROM review_versions v WHERE v.settlement_id = review_versions.settlement_id)",
        params![cutoff],
    )?;
    tx.execute(
        "DELETE FROM review_versions WHERE settlement_id IN (SELECT id FROM review_settlements WHERE standing IN ('set_aside','handed_off') AND changed_at < ?1)",
        params![cutoff],
    )?;
    tx.execute(
        "DELETE FROM review_settlements WHERE standing IN ('set_aside','handed_off') AND changed_at < ?1",
        params![cutoff],
    )?;
    for (project, commit) in &aged.contained {
        tx.execute(
            "DELETE FROM review_versions WHERE settlement_id IN (SELECT id FROM review_settlements WHERE project=?1 AND commit_id=?2)",
            params![project.as_str(), commit.as_str()],
        )?;
        tx.execute(
            "DELETE FROM review_settlements WHERE project=?1 AND commit_id=?2",
            params![project.as_str(), commit.as_str()],
        )?;
    }
    for (project, commit) in aged.contained.iter().chain(&aged.unreached) {
        tx.execute(
            "DELETE FROM review_exemptions WHERE project=?1 AND commit_id=?2",
            params![project.as_str(), commit.as_str()],
        )?;
        tx.execute(
            "DELETE FROM review_derived_approvals WHERE project=?1 AND candidate=?2 AND imported=1",
            params![project.as_str(), commit.as_str()],
        )?;
    }
    Ok(())
}

/// The commit of `project` whose standing verdict has a version whose report
/// digest equals `digest`, breaking ties to the most recently recorded version.
/// Read-only and unlocked once the store is at its current schema.
pub(super) fn commit_with_report(
    home: &Home,
    project: &ProjectSlug,
    digest: &ContentDigest,
) -> Result<Option<CommitSha>, ReviewError> {
    let Some(conn) = reader(home)? else {
        return Ok(None);
    };
    let head: Option<String> = conn
        .query_row(
            "SELECT s.commit_id
             FROM review_versions v
             JOIN review_settlements s ON s.id = v.settlement_id
             WHERE s.project = ?1 AND s.standing = 'stands' AND v.name = ?2
             ORDER BY julianday(v.recorded_at) DESC, v.settlement_id DESC, v.number DESC
             LIMIT 1",
            params![project.as_str(), digest.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    head.map(|sha| CommitSha::parse(&sha).map_err(|_| ReviewError::Record("head".into())))
        .transpose()
}

/// The commits of `project` whose evidence was last changed before
/// `cutoff`: those a recording command asks git whether the canonical
/// branch contains.
pub(super) fn aged_commits(
    conn: &Connection,
    project: &ProjectSlug,
    cutoff: Timestamp,
) -> Result<Vec<CommitSha>, ReviewError> {
    let cutoff = cutoff.to_string();
    let mut statement = conn.prepare(
        "SELECT commit_id FROM review_settlements WHERE project=?1 AND changed_at < ?2
         UNION SELECT commit_id FROM review_exemptions WHERE project=?1 AND recorded_at < ?2
         UNION SELECT candidate FROM review_derived_approvals WHERE project=?1 AND imported=1 AND recorded_at < ?2",
    )?;
    let rows = statement
        .query_map(params![project.as_str(), cutoff], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.iter()
        .map(|sha| CommitSha::parse(sha).map_err(|_| ReviewError::Record("commit".into())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_review_db_on_disk_refuses_reads_and_writes_with_install_door() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        std::fs::write(home.state_dir().join("review.db"), b"legacy").unwrap();

        let read_err = reader(&home).unwrap_err();
        assert!(
            matches!(read_err, ReviewError::Refused(ref message) if message.contains("instrukt install")),
            "{read_err}"
        );
        let write_err = open(&home).unwrap_err();
        assert!(
            matches!(write_err, ReviewError::Refused(ref message) if message.contains("instrukt install")),
            "{write_err}"
        );
    }

    #[test]
    fn record_appends_review_recorded_atomically_in_state_db_transaction() {
        use instrukt_core::git;
        use instrukt_runner::event_log::DbEventLog;
        use instrukt_runner::state::RunnerState;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.name", "Test"],
            vec!["config", "user.email", "test@example.com"],
            vec!["config", "commit.gpgsign", "false"],
            vec!["config", "init.defaultBranch", "main"],
        ] {
            git::run(&root, args).unwrap();
        }
        let commit = |file: &str, msg: &str| {
            std::fs::write(root.join(file), msg).unwrap();
            git::run(&root, ["add", "-A"]).unwrap();
            git::run(&root, ["commit", "-qm", msg]).unwrap();
            git::run(&root, ["rev-parse", "HEAD"]).unwrap()
        };
        let base = commit("base.txt", "base");
        git::run(&root, ["checkout", "-qb", "side"]).unwrap();
        let head = commit("side.txt", "side");
        git::run(&root, ["checkout", "-q", "main"]).unwrap();

        let home = Home::at_user_home(dir.path().join("user"));
        std::fs::create_dir_all(home.root()).unwrap();
        let now: Timestamp = "2026-12-05T12:00:00Z".parse().unwrap();
        let log = DbEventLog::new(RunnerState::new(&home), now);
        let project = super::super::project(ProjectSlug::parse("demo").unwrap(), &root);

        let recorded = super::super::record(
            &home,
            &instrukt_core::config::Env::default(),
            &project,
            &super::super::RecordRequest {
                head: head.clone(),
                base,
                verdict: Verdict::Approve,
                report: "# Review\n\nLooks good.\n".into(),
                caller: Some(SessionRef::parse("t3:reviewer-1").unwrap()),
            },
            Some(&log),
            &|| now,
        )
        .unwrap();
        assert_eq!(recorded.version, 1);

        let conn = reader(&home).unwrap().unwrap();
        let (event_name, event_head, event_verdict): (String, String, String) = conn
            .query_row(
                "SELECT name, json_extract(payload, '$.head'), json_extract(payload, '$.verdict')
                 FROM events WHERE name = 'runner.review_recorded'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(event_name, "runner.review_recorded");
        assert_eq!(event_head, head);
        assert_eq!(event_verdict, "approve");
        assert_eq!(
            commit_with_report(
                &home,
                &project.slug,
                &ContentDigest::of("# Review\n\nLooks good.\n"),
            )
            .unwrap(),
            Some(CommitSha::parse(&head).unwrap())
        );
        assert_eq!(
            commit_with_report(&home, &project.slug, &ContentDigest::of("# Other\n")).unwrap(),
            None
        );
        assert!(!home.state_dir().join("review.db").exists());
        assert!(!home.state_dir().join("review-publication.db").exists());
    }
}
