//! Published conditional-request validator contract over Runner-owned
//! `request_validators` in `state/instrukt.db`
//! (`project/instrukt/design/architecture/homes`,
//! `project/instrukt/spec/domain/runner`,
//! `project/instrukt/spec/feature/work/state-database`).
//!
//! Runner owns every SQL read, write, and prune against `request_validators`.
//! Other contexts — `work`'s GitHub comment/review surface polling (both
//! mentions and pull-request co-review) under [`SURFACE_PREFIX`] and review
//! observation/recognition under [`REVIEW_PREFIX`] — read cached ETags
//! lock-free before HTTP requests and commit updates in short WAL transactions
//! strictly outside network I/O.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::state::{self, RunnerState, StateError};

/// Unified key prefix isolating GitHub comment/review surface conditional
/// validators (mentions and pull-request co-review) from CI polling validators
/// in `request_validators`. Consumer scopes stay disjoint beneath this prefix
/// (`surface:mention:…` vs `surface:review:…`) so independent consumers never
/// mask each other's conditional `304 Not Modified` reads.
pub const SURFACE_PREFIX: &str = "surface:";

/// Sub-prefix for pull-request co-review surface validators beneath
/// [`SURFACE_PREFIX`].
pub const SURFACE_REVIEW_PREFIX: &str = "surface:review:";

/// Key prefix isolating review observation and recognition conditional
/// validators from CI polling validators in `request_validators`.
pub const REVIEW_PREFIX: &str = "review:";

/// Key prefix isolating repository webhook connection proof and delivery-list
/// conditional validators from CI polling validators in `request_validators`.
pub const WEBHOOK_PREFIX: &str = "webhook:";

/// Validator key holding a project's reduced GitHub webhook connection proof
/// and conditional ETag (`webhook:hooks`).
pub const WEBHOOK_HOOKS_KEY: &str = "webhook:hooks";

/// Validator key holding the reacting computer's conditional ETag for a
/// project's GitHub webhook delivery list (`webhook:deliveries`).
pub const WEBHOOK_DELIVERIES_KEY: &str = "webhook:deliveries";

/// Validator key for one todo mention surface.
pub fn surface_mention_key(todo_id: &str, surface_kind: &str, target_number: u64) -> String {
    format!("{SURFACE_PREFIX}mention:{todo_id}:{surface_kind}:{target_number}")
}

/// Prefix matching all mention validators of one `(todo_id, surface_kind)`.
pub fn surface_mention_surface_prefix(todo_id: &str, surface_kind: &str) -> String {
    format!("{SURFACE_PREFIX}mention:{todo_id}:{surface_kind}:")
}

/// Prefix matching all mention validators of one `todo_id`.
pub fn surface_mention_todo_prefix(todo_id: &str) -> String {
    format!("{SURFACE_PREFIX}mention:{todo_id}:")
}

/// Validator key for one pull-request co-review surface.
pub fn surface_review_key(pull_request: u64, surface_kind: &str) -> String {
    format!("{SURFACE_REVIEW_PREFIX}{pull_request}:{surface_kind}")
}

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

    /// Lock-free WAL lookup of the stored ETag for `(project, key)`.
    pub fn get_etag(&self, project: &ProjectSlug, key: &str) -> Result<Option<String>, StateError> {
        let found = self.state.read(|conn, path| {
            conn.query_row(
                "SELECT etag FROM request_validators WHERE project = ?1 AND request = ?2",
                params![project.as_str(), key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(state::sql(path))
        })?;
        Ok(found.flatten())
    }

    /// Upserts `(project, key, etag)` with an empty body inside an active
    /// `state/writer.lock` transaction when absent or changed.
    pub fn put_etag_in_tx(
        tx: &Transaction<'_>,
        project: &ProjectSlug,
        key: &str,
        etag: &str,
    ) -> Result<(), StateError> {
        upsert_in_tx(tx, project, key, etag, "")
    }

    /// Upserts one validator with what is kept beside it, inside an active
    /// `state/writer.lock` transaction when absent or changed.
    pub fn put_in_tx(
        tx: &Transaction<'_>,
        project: &ProjectSlug,
        key: &str,
        kept: &CachedValidator,
    ) -> Result<(), StateError> {
        upsert_in_tx(tx, project, key, &kept.etag, &kept.body)
    }

    /// Deletes one `(project, key)` validator row inside an active transaction.
    pub fn delete_in_tx(
        tx: &Transaction<'_>,
        project: &ProjectSlug,
        key: &str,
    ) -> Result<(), StateError> {
        let path = state::db_path(tx);
        tx.execute(
            "DELETE FROM request_validators WHERE project = ?1 AND request = ?2",
            params![project.as_str(), key],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    }

    /// Deletes every validator row for `project` whose `request` starts with
    /// literal `prefix`.
    pub fn delete_prefix_in_tx(
        tx: &Transaction<'_>,
        project: &ProjectSlug,
        prefix: &str,
    ) -> Result<(), StateError> {
        let path = state::db_path(tx);
        tx.execute(
            "DELETE FROM request_validators
             WHERE project = ?1 AND substr(request, 1, length(?2)) = ?2",
            params![project.as_str(), prefix],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    }

    /// Short local `state/writer.lock` wrapper around [`Self::put_etag_in_tx`].
    pub fn put_etag(&self, project: &ProjectSlug, key: &str, etag: &str) -> Result<(), StateError> {
        self.state
            .write(|tx| Self::put_etag_in_tx(tx, project, key, etag))
    }

    /// Short local `state/writer.lock` wrapper around [`Self::delete_in_tx`].
    pub fn delete(&self, project: &ProjectSlug, key: &str) -> Result<(), StateError> {
        self.state.write(|tx| Self::delete_in_tx(tx, project, key))
    }

    /// Short local `state/writer.lock` wrapper around [`Self::delete_prefix_in_tx`].
    pub fn delete_prefix(&self, project: &ProjectSlug, prefix: &str) -> Result<(), StateError> {
        self.state
            .write(|tx| Self::delete_prefix_in_tx(tx, project, prefix))
    }

    /// Lock-free read of a single validator entry for `(project, request)` on an
    /// already-open read connection (for single-snapshot offline traversals).
    pub fn get_on(
        conn: &Connection,
        path: &Path,
        project: &ProjectSlug,
        request: &str,
    ) -> Result<Option<CachedValidator>, StateError> {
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
    }

    /// Lock-free read of a single validator entry for `(project, request)`.
    pub fn get(
        &self,
        project: &ProjectSlug,
        request: &str,
    ) -> Result<Option<CachedValidator>, StateError> {
        Ok(self
            .state
            .read(|conn, path| Self::get_on(conn, path, project, request))?
            .flatten())
    }

    /// Key-only lock-free listing of validator keys for `project` starting with
    /// literal `prefix` (loads no response bodies).
    pub fn list_keys_with_prefix(
        &self,
        project: &ProjectSlug,
        prefix: &str,
    ) -> Result<Vec<String>, StateError> {
        Ok(self
            .state
            .read(|conn, path| {
                let sql = state::sql(path);
                let mut statement = conn
                    .prepare(
                        "SELECT request FROM request_validators
                         WHERE project = ?1 AND substr(request, 1, length(?2)) = ?2",
                    )
                    .map_err(&sql)?;
                let keys = statement
                    .query_map(params![project.as_str(), prefix], |row| {
                        row.get::<_, String>(0)
                    })
                    .map_err(&sql)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(&sql)?;
                Ok(keys)
            })?
            .unwrap_or_default())
    }

    /// Deletes the named validator keys for `project` in one short write
    /// transaction. Returns `Ok(0)` without acquiring `writer.lock` when
    /// `keys` is empty.
    pub fn delete_keys(&self, project: &ProjectSlug, keys: &[String]) -> Result<usize, StateError> {
        if keys.is_empty() {
            return Ok(0);
        }
        self.state.write(|tx| {
            let path = state::db_path(tx);
            let mut deleted = 0usize;
            for key in keys {
                deleted += tx
                    .execute(
                        "DELETE FROM request_validators WHERE project = ?1 AND request = ?2",
                        params![project.as_str(), key],
                    )
                    .map_err(state::sql(&path))?;
            }
            Ok(deleted)
        })
    }

    /// Lock-free read of all validator entries for `project` whose `request`
    /// key starts with literal `prefix`.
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

    /// Deletes all validator rows for `project` starting with literal `prefix`
    /// whose `request` key is not in `keep_keys`, in one short write transaction.
    pub fn prune_prefix(
        &self,
        project: &ProjectSlug,
        prefix: &str,
        keep_keys: &BTreeSet<String>,
    ) -> Result<usize, StateError> {
        self.state
            .write(|tx| prune_prefix_in_tx(tx, project, prefix, keep_keys))
    }

    /// Upserts/deletes `entries` and prunes stale keys under literal `prefix`
    /// outside `keep_keys` in one atomic short write transaction.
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

fn upsert_in_tx(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    request: &str,
    etag: &str,
    body: &str,
) -> Result<(), StateError> {
    let path = state::db_path(tx);
    tx.execute(
        "INSERT INTO request_validators (project, request, etag, body) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (project, request) DO UPDATE SET etag = excluded.etag, body = excluded.body
         WHERE etag IS NOT excluded.etag OR body IS NOT excluded.body",
        params![project.as_str(), request, etag, body],
    )
    .map_err(state::sql(&path))?;
    Ok(())
}

fn save_in_tx(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    entries: &BTreeMap<String, Option<CachedValidator>>,
) -> Result<(), StateError> {
    for (request, entry) in entries {
        match entry {
            Some(cached) => upsert_in_tx(tx, project, request, &cached.etag, &cached.body)?,
            None => RequestValidators::delete_in_tx(tx, project, request)?,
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

    #[test]
    fn put_get_delete_and_escaped_prefix_pruning_scope_strictly() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo").unwrap();
        let other = ProjectSlug::parse("other").unwrap();
        let validators = RequestValidators::new(RunnerState::new(&home));

        assert_eq!(
            validators
                .get_etag(&project, "surface:mention:t_1:issue_comments:1")
                .unwrap(),
            None
        );

        validators
            .put_etag(&project, "surface:mention:t_1:issue_comments:1", "\"e1\"")
            .unwrap();
        validators
            .put_etag(&project, "surface:mention:t_1:pr_reviews:2", "\"e2\"")
            .unwrap();
        // `tX1` must NOT be matched by literal `t_1` prefix!
        validators
            .put_etag(&project, "surface:mention:tX1:issue_comments:1", "\"e3\"")
            .unwrap();
        // Same prefix under another project must stay untouched.
        validators
            .put_etag(&other, "surface:mention:t_1:issue_comments:1", "\"e4\"")
            .unwrap();

        assert_eq!(
            validators
                .get_etag(&project, "surface:mention:t_1:issue_comments:1")
                .unwrap()
                .as_deref(),
            Some("\"e1\"")
        );

        // Update existing key in place.
        validators
            .put_etag(
                &project,
                "surface:mention:t_1:issue_comments:1",
                "\"e1-v2\"",
            )
            .unwrap();
        assert_eq!(
            validators
                .get_etag(&project, "surface:mention:t_1:issue_comments:1")
                .unwrap()
                .as_deref(),
            Some("\"e1-v2\"")
        );

        // Prefix delete removes only `surface:mention:t_1:*` for `demo`.
        validators
            .delete_prefix(&project, "surface:mention:t_1:")
            .unwrap();
        assert_eq!(
            validators
                .get_etag(&project, "surface:mention:t_1:issue_comments:1")
                .unwrap(),
            None
        );
        assert_eq!(
            validators
                .get_etag(&project, "surface:mention:t_1:pr_reviews:2")
                .unwrap(),
            None
        );
        assert_eq!(
            validators
                .get_etag(&project, "surface:mention:tX1:issue_comments:1")
                .unwrap()
                .as_deref(),
            Some("\"e3\""),
            "literal prefix matching must treat `_` literally"
        );
        assert_eq!(
            validators
                .get_etag(&other, "surface:mention:t_1:issue_comments:1")
                .unwrap()
                .as_deref(),
            Some("\"e4\""),
            "prefix delete must scope to project"
        );

        validators
            .delete(&project, "surface:mention:tX1:issue_comments:1")
            .unwrap();
        assert_eq!(
            validators
                .get_etag(&project, "surface:mention:tX1:issue_comments:1")
                .unwrap(),
            None
        );
    }
}
