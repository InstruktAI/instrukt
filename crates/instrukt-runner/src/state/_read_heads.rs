//! Durable `read_heads` external bookkeeping in `state/instrukt.db`
//! (`project/instrukt/spec/domain/runner`, Read heads;
//! `project/instrukt/spec/feature/work/state-database`).
//!
//! Records the last commit SHA read or opened per Git-observed subject
//! (`candidate`, `canonical`, `dependency`, `proposal`) so both long-lived
//! `instrukt run` and one-shot `instrukt tick` read a newly Git-discovered head
//! once and make zero GitHub calls for already-read heads between sweeps.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::state_db::rusqlite::{OptionalExtension as _, params};
use jiff::Timestamp;

use super::{RunnerState, StateError, db_path, invalid, sql};

/// Closed set of Git-observed subjects tracked in `read_heads`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReadSubjectKind {
    Candidate,
    Canonical,
    Dependency,
    Proposal,
}

impl ReadSubjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::Canonical => "canonical",
            Self::Dependency => "dependency",
            Self::Proposal => "proposal",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "candidate" => Some(Self::Candidate),
            "canonical" => Some(Self::Canonical),
            "dependency" => Some(Self::Dependency),
            "proposal" => Some(Self::Proposal),
            _ => None,
        }
    }
}

/// Lock-free read of all recorded `read_heads` rows for `project`.
pub fn load_read_heads(
    state: &RunnerState,
    project: &ProjectSlug,
) -> Result<BTreeMap<(ReadSubjectKind, String), CommitSha>, StateError> {
    let loaded = state.read(|conn, path| {
        let on_sql = sql(path);
        let mut stmt = conn
            .prepare("SELECT subject_kind, subject_key, head FROM read_heads WHERE project = ?1")
            .map_err(&on_sql)?;
        let rows = stmt
            .query_map(params![project.as_str()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(&on_sql)?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (kind_raw, key, head_raw) = row.map_err(&on_sql)?;
            let kind = ReadSubjectKind::parse(&kind_raw)
                .ok_or_else(|| invalid(path, format!("unknown read_heads kind `{kind_raw}`")))?;
            let head = CommitSha::parse(&head_raw).map_err(|err| invalid(path, err))?;
            out.insert((kind, key), head);
        }
        Ok(out)
    })?;
    Ok(loaded.unwrap_or_default())
}

/// The head recorded for the project's one subject of `kind` (`candidate` or
/// `canonical`), with the moment its read first finished.
pub fn head_first_read(
    state: &RunnerState,
    project: &ProjectSlug,
    kind: ReadSubjectKind,
) -> Result<Option<(CommitSha, Timestamp)>, StateError> {
    let found = state.read(|conn, path| {
        conn.query_row(
            "SELECT head, observed_at FROM read_heads
             WHERE project = ?1 AND subject_kind = ?2 AND subject_key = ''",
            params![project.as_str(), kind.as_str()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(sql(path))?
        .map(|(head, at)| {
            Ok((
                CommitSha::parse(&head).map_err(|err| invalid(path, err))?,
                at.parse::<Timestamp>().map_err(|err| invalid(path, err))?,
            ))
        })
        .transpose()
    })?;
    Ok(found.flatten())
}

/// Persists completed subject heads for `project` in one short `state/writer.lock`
/// transaction strictly off the network.
pub fn record_read_heads(
    state: &RunnerState,
    project: &ProjectSlug,
    entries: &[(ReadSubjectKind, &str, &CommitSha)],
    now: Timestamp,
) -> Result<(), StateError> {
    if entries.is_empty() {
        return Ok(());
    }
    let observed_at = now.to_string();
    state.write(|tx| {
        let path = db_path(tx);
        let on_sql = sql(&path);
        let mut stmt = tx
            .prepare(
                "INSERT INTO read_heads (project, subject_kind, subject_key, head, observed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (project, subject_kind, subject_key)
                 DO UPDATE SET head = excluded.head, observed_at = excluded.observed_at",
            )
            .map_err(&on_sql)?;
        for (kind, key, head) in entries {
            stmt.execute(params![
                project.as_str(),
                kind.as_str(),
                *key,
                head.as_str(),
                &observed_at,
            ])
            .map_err(&on_sql)?;
        }
        Ok(())
    })
}

/// Whether `loaded` contains any row of `kind` whose key is no longer in
/// `live_keys`, allowing callers to skip a no-op `state/writer.lock` prune.
pub fn read_heads_need_prune(
    loaded: &BTreeMap<(ReadSubjectKind, String), CommitSha>,
    kind: ReadSubjectKind,
    live_keys: &BTreeSet<String>,
) -> bool {
    loaded
        .keys()
        .any(|(entry_kind, key)| *entry_kind == kind && !live_keys.contains(key))
}

/// Deletes `read_heads` rows for `(project, kind)` whose `subject_key` is absent
/// from `live_keys`, preserving rows of all other kinds.
pub fn prune_read_heads(
    state: &RunnerState,
    project: &ProjectSlug,
    kind: ReadSubjectKind,
    live_keys: &BTreeSet<String>,
) -> Result<(), StateError> {
    state.write(|tx| {
        let path = db_path(tx);
        let on_sql = sql(&path);
        let mut stmt = tx
            .prepare("SELECT subject_key FROM read_heads WHERE project = ?1 AND subject_kind = ?2")
            .map_err(&on_sql)?;
        let existing: Vec<String> = stmt
            .query_map(params![project.as_str(), kind.as_str()], |row| row.get(0))
            .map_err(&on_sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(&on_sql)?;
        drop(stmt);
        let mut del = tx
            .prepare(
                "DELETE FROM read_heads
                 WHERE project = ?1 AND subject_kind = ?2 AND subject_key = ?3",
            )
            .map_err(&on_sql)?;
        for key in existing {
            if !live_keys.contains(&key) {
                del.execute(params![project.as_str(), kind.as_str(), &key])
                    .map_err(&on_sql)?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::home::Home;

    fn sha(ch: char) -> Result<CommitSha, Box<dyn std::error::Error>> {
        Ok(CommitSha::parse(&ch.to_string().repeat(40))?)
    }

    #[test]
    fn round_trips_across_fresh_states_replaces_heads_and_prunes_by_kind()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo")?;
        let now: Timestamp = "2030-01-10T12:00:00Z".parse()?;
        let later: Timestamp = "2030-01-10T12:05:00Z".parse()?;

        let c1 = sha('1')?;
        let c2 = sha('2')?;
        let m1 = sha('a')?;
        let d1 = sha('b')?;
        let d2 = sha('c')?;
        let p1 = sha('d')?;

        let first = RunnerState::new(&home);
        assert!(load_read_heads(&first, &project)?.is_empty());

        record_read_heads(
            &first,
            &project,
            &[
                (ReadSubjectKind::Candidate, "integrate", &c1),
                (ReadSubjectKind::Canonical, "main", &m1),
                (ReadSubjectKind::Dependency, "renovate/foo", &d1),
                (ReadSubjectKind::Dependency, "renovate/bar", &d2),
                (ReadSubjectKind::Proposal, "proposal/one", &p1),
            ],
            now,
        )?;

        // Fresh RunnerState instance (simulating a separate `instrukt tick` process).
        let second = RunnerState::new(&home);
        let loaded = load_read_heads(&second, &project)?;
        assert_eq!(
            loaded.get(&(ReadSubjectKind::Candidate, "integrate".into())),
            Some(&c1)
        );
        assert_eq!(
            loaded.get(&(ReadSubjectKind::Canonical, "main".into())),
            Some(&m1)
        );
        assert_eq!(
            loaded.get(&(ReadSubjectKind::Dependency, "renovate/foo".into())),
            Some(&d1)
        );
        assert_eq!(
            loaded.get(&(ReadSubjectKind::Proposal, "proposal/one".into())),
            Some(&p1)
        );

        // Head replacement updates in place.
        record_read_heads(
            &second,
            &project,
            &[(ReadSubjectKind::Candidate, "integrate", &c2)],
            later,
        )?;
        let after_replace = load_read_heads(&second, &project)?;
        assert_eq!(
            after_replace.get(&(ReadSubjectKind::Candidate, "integrate".into())),
            Some(&c2)
        );

        // No-op prune detection returns false when live keys match loaded keys.
        let both_deps = BTreeSet::from(["renovate/foo".into(), "renovate/bar".into()]);
        assert!(!read_heads_need_prune(
            &after_replace,
            ReadSubjectKind::Dependency,
            &both_deps
        ));

        // Pruning dependency keys deletes stale branches while preserving other kinds.
        let live_deps = BTreeSet::from(["renovate/foo".into()]);
        assert!(read_heads_need_prune(
            &after_replace,
            ReadSubjectKind::Dependency,
            &live_deps
        ));
        prune_read_heads(&second, &project, ReadSubjectKind::Dependency, &live_deps)?;

        let after_prune = load_read_heads(&second, &project)?;
        assert_eq!(
            after_prune.get(&(ReadSubjectKind::Dependency, "renovate/foo".into())),
            Some(&d1)
        );
        assert!(!after_prune.contains_key(&(ReadSubjectKind::Dependency, "renovate/bar".into())));
        assert_eq!(
            after_prune.get(&(ReadSubjectKind::Candidate, "integrate".into())),
            Some(&c2)
        );
        assert_eq!(
            after_prune.get(&(ReadSubjectKind::Proposal, "proposal/one".into())),
            Some(&p1)
        );

        // Pruning candidate with empty live set clears candidate row alone.
        prune_read_heads(
            &second,
            &project,
            ReadSubjectKind::Candidate,
            &BTreeSet::new(),
        )?;
        let final_heads = load_read_heads(&second, &project)?;
        assert!(!final_heads.contains_key(&(ReadSubjectKind::Candidate, "integrate".into())));
        assert_eq!(
            final_heads.get(&(ReadSubjectKind::Canonical, "main".into())),
            Some(&m1)
        );
        Ok(())
    }
}
