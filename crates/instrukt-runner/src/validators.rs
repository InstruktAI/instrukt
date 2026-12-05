//! Published contract over Runner-owned `request_validators` in
//! `state/instrukt.db` (`project/instrukt/spec/domain/context-map`,
//! `project/instrukt/spec/feature/work/state-database`).
//!
//! Runner owns every SQL read, write, and prune against `request_validators`.
//! Consumers such as review observation (`review:pulls:page:<page>`) and
//! Work's review publication/recognition (`review:statuses:<commit>:page:<page>`,
//! `review:pull_reviews:<pull>:page:<page>`, `review:pull_review:<pull>:<id>`)
//! read cached ETags lock-free before HTTP requests and commit updates in short
//! WAL transactions strictly outside network I/O.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, Transaction, params};

use crate::state::{self, RunnerState, StateError};

/// One cached conditional HTTP response: its `ETag` validator and response body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedValidator {
    pub etag: String,
    pub body: String,
}

/// Published read/write/prune handle over Runner-owned `request_validators`.
#[derive(Debug, Clone)]
pub struct RequestValidators {
    state: RunnerState,
}

impl RequestValidators {
    pub fn new(state: RunnerState) -> Self {
        Self { state }
    }

    pub fn for_home(home: &Home) -> Self {
        Self::new(RunnerState::new(home))
    }

    /// Lock-free read of a single validator entry for `(project, request)`.
    pub fn get(
        &self,
        project: &ProjectSlug,
        request: &str,
    ) -> Result<Option<CachedValidator>, StateError> {
        Ok(self
            .state
            .read(|conn, path| {
                conn.query_row(
                    "SELECT etag, body FROM request_validators WHERE project = ?1 AND request = ?2",
                    params![project.as_str(), request],
                    |row| {
                        Ok(CachedValidator {
                            etag: row.get(0)?,
                            body: row.get(1)?,
                        })
                    },
                )
                .optional()
                .map_err(state::sql(path))
            })?
            .flatten())
    }

    /// Lock-free read of all validator entries for `project` whose `request`
    /// key starts with `prefix`.
    pub fn load_prefix(
        &self,
        project: &ProjectSlug,
        prefix: &str,
    ) -> Result<BTreeMap<String, CachedValidator>, StateError> {
        Ok(self
            .state
            .read(|conn, path| {
                let sql = state::sql(path);
                let mut statement = conn
                    .prepare(
                        "SELECT request, etag, body FROM request_validators
                         WHERE project = ?1 AND substr(request, 1, length(?2)) = ?2",
                    )
                    .map_err(&sql)?;
                let rows = statement
                    .query_map(params![project.as_str(), prefix], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            CachedValidator {
                                etag: row.get(1)?,
                                body: row.get(2)?,
                            },
                        ))
                    })
                    .map_err(&sql)?
                    .collect::<Result<BTreeMap<_, _>, _>>()
                    .map_err(&sql)?;
                Ok(rows)
            })?
            .unwrap_or_default())
    }

    /// Upserts (`Some`) or deletes (`None`) validator entries for `project` in
    /// one short write transaction under `state/writer.lock`.
    pub fn save(
        &self,
        project: &ProjectSlug,
        entries: &BTreeMap<String, Option<CachedValidator>>,
    ) -> Result<(), StateError> {
        if entries.is_empty() {
            return Ok(());
        }
        self.state.write(|tx| save_in_tx(tx, project, entries))
    }

    /// Deletes all validator rows for `project` starting with `prefix` whose
    /// `request` key is not in `keep_keys`, in one short write transaction.
    pub fn prune_prefix(
        &self,
        project: &ProjectSlug,
        prefix: &str,
        keep_keys: &BTreeSet<String>,
    ) -> Result<usize, StateError> {
        self.state
            .write(|tx| prune_prefix_in_tx(tx, project, prefix, keep_keys))
    }

    /// Upserts/deletes `entries` and prunes stale keys under `prefix` outside
    /// `keep_keys` in one atomic short write transaction.
    pub fn save_and_prune_prefix(
        &self,
        project: &ProjectSlug,
        prefix: &str,
        entries: &BTreeMap<String, Option<CachedValidator>>,
        keep_keys: &BTreeSet<String>,
    ) -> Result<usize, StateError> {
        self.state.write(|tx| {
            save_in_tx(tx, project, entries)?;
            prune_prefix_in_tx(tx, project, prefix, keep_keys)
        })
    }
}

fn save_in_tx(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    entries: &BTreeMap<String, Option<CachedValidator>>,
) -> Result<(), StateError> {
    let path = state::db_path(tx);
    let sql = state::sql(&path);
    for (request, entry) in entries {
        match entry {
            Some(cached) => {
                tx.execute(
                    "INSERT INTO request_validators (project, request, etag, body) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (project, request) DO UPDATE SET etag = excluded.etag, body = excluded.body
                     WHERE etag IS NOT excluded.etag OR body IS NOT excluded.body",
                    params![project.as_str(), request, cached.etag, cached.body],
                )
                .map_err(&sql)?;
            }
            None => {
                tx.execute(
                    "DELETE FROM request_validators WHERE project = ?1 AND request = ?2",
                    params![project.as_str(), request],
                )
                .map_err(&sql)?;
            }
        }
    }
    Ok(())
}

fn prune_prefix_in_tx(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    prefix: &str,
    keep_keys: &BTreeSet<String>,
) -> Result<usize, StateError> {
    let path = state::db_path(tx);
    let sql = state::sql(&path);
    let keep = serde_json::to_string(&keep_keys.iter().map(String::as_str).collect::<Vec<_>>())
        .map_err(|error| state::invalid(&path, error))?;
    tx.execute(
        "DELETE FROM request_validators
         WHERE project = ?1
           AND substr(request, 1, length(?2)) = ?2
           AND request NOT IN (SELECT value FROM json_each(?3))",
        params![project.as_str(), prefix, keep],
    )
    .map_err(&sql)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_save_and_prune_prefix_isolate_keys_by_prefix_and_project() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let validators = RequestValidators::for_home(&home);
        let demo = ProjectSlug::parse("demo").unwrap();
        let other = ProjectSlug::parse("other").unwrap();

        let mut entries = BTreeMap::new();
        entries.insert(
            "review:pulls:page:1".into(),
            Some(CachedValidator {
                etag: "\"e1\"".into(),
                body: "[1]".into(),
            }),
        );
        entries.insert(
            "review:pulls:page:2".into(),
            Some(CachedValidator {
                etag: "\"e2\"".into(),
                body: "[2]".into(),
            }),
        );
        entries.insert(
            "ci:status:abc".into(),
            Some(CachedValidator {
                etag: "\"c1\"".into(),
                body: "{}".into(),
            }),
        );
        validators.save(&demo, &entries).unwrap();
        validators
            .save(
                &other,
                &BTreeMap::from([(
                    "review:pulls:page:1".into(),
                    Some(CachedValidator {
                        etag: "\"o1\"".into(),
                        body: "[9]".into(),
                    }),
                )]),
            )
            .unwrap();

        let loaded = validators.load_prefix(&demo, "review:pulls:page:").unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded["review:pulls:page:1"].etag, "\"e1\"");

        let keep = BTreeSet::from(["review:pulls:page:1".to_owned()]);
        let pruned = validators
            .prune_prefix(&demo, "review:pulls:page:", &keep)
            .unwrap();
        assert_eq!(pruned, 1);
        assert!(
            validators
                .get(&demo, "review:pulls:page:2")
                .unwrap()
                .is_none()
        );
        assert!(validators.get(&demo, "ci:status:abc").unwrap().is_some());
        assert!(
            validators
                .get(&other, "review:pulls:page:1")
                .unwrap()
                .is_some()
        );
    }
}
