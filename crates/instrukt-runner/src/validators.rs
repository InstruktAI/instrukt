//! Published conditional-request validator contract over Runner's
//! `request_validators` table (`project/instrukt/design/architecture/homes`,
//! `project/instrukt/spec/domain/runner`).
//!
//! Runner owns `request_validators` in `state/instrukt.db`; other contexts
//! (such as `work`'s GitHub mention polling under [`MENTIONS_PREFIX`]) read,
//! update, and prune their own validator keys exclusively through this module.

use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, Transaction, params};

use crate::state::{self, RunnerState, StateError};

/// Key prefix isolating GitHub mention conditional validators from CI polling
/// validators in `request_validators`.
pub const MENTIONS_PREFIX: &str = "mentions:";

/// Published read/write handle over `request_validators` in `state/instrukt.db`.
#[derive(Debug, Clone)]
pub struct RequestValidators {
    state: RunnerState,
}

impl RequestValidators {
    pub fn new(state: RunnerState) -> Self {
        Self { state }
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
        let path = state::db_path(tx);
        tx.execute(
            "INSERT INTO request_validators (project, request, etag, body)
             VALUES (?1, ?2, ?3, '')
             ON CONFLICT (project, request) DO UPDATE SET etag = excluded.etag, body = ''
             WHERE etag IS NOT excluded.etag OR body IS NOT ''",
            params![project.as_str(), key, etag],
        )
        .map_err(state::sql(&path))?;
        Ok(())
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
    /// literal `prefix` (escaping SQL `LIKE` wildcards `_`, `%`, and `\`).
    pub fn delete_prefix_in_tx(
        tx: &Transaction<'_>,
        project: &ProjectSlug,
        prefix: &str,
    ) -> Result<(), StateError> {
        let path = state::db_path(tx);
        let pattern = escape_like_prefix(prefix);
        tx.execute(
            "DELETE FROM request_validators
             WHERE project = ?1 AND request LIKE ?2 ESCAPE '\\'",
            params![project.as_str(), pattern],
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
}

fn escape_like_prefix(prefix: &str) -> String {
    let mut escaped = String::with_capacity(prefix.len() + 1);
    for ch in prefix.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped.push('%');
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::home::Home;

    #[test]
    fn put_get_delete_and_escaped_prefix_pruning_scope_strictly() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo").unwrap();
        let other = ProjectSlug::parse("other").unwrap();
        let validators = RequestValidators::new(RunnerState::new(&home));

        assert_eq!(
            validators
                .get_etag(&project, "mentions:t_1:issue_comments:1")
                .unwrap(),
            None
        );

        validators
            .put_etag(&project, "mentions:t_1:issue_comments:1", "\"e1\"")
            .unwrap();
        validators
            .put_etag(&project, "mentions:t_1:pr_reviews:2", "\"e2\"")
            .unwrap();
        // `tX1` must NOT be matched by literal `t_1` prefix!
        validators
            .put_etag(&project, "mentions:tX1:issue_comments:1", "\"e3\"")
            .unwrap();
        // Same prefix under another project must stay untouched.
        validators
            .put_etag(&other, "mentions:t_1:issue_comments:1", "\"e4\"")
            .unwrap();

        assert_eq!(
            validators
                .get_etag(&project, "mentions:t_1:issue_comments:1")
                .unwrap()
                .as_deref(),
            Some("\"e1\"")
        );

        // Update existing key in place.
        validators
            .put_etag(&project, "mentions:t_1:issue_comments:1", "\"e1-v2\"")
            .unwrap();
        assert_eq!(
            validators
                .get_etag(&project, "mentions:t_1:issue_comments:1")
                .unwrap()
                .as_deref(),
            Some("\"e1-v2\"")
        );

        // Prefix delete removes only `mentions:t_1:*` for `demo`.
        validators.delete_prefix(&project, "mentions:t_1:").unwrap();
        assert_eq!(
            validators
                .get_etag(&project, "mentions:t_1:issue_comments:1")
                .unwrap(),
            None
        );
        assert_eq!(
            validators
                .get_etag(&project, "mentions:t_1:pr_reviews:2")
                .unwrap(),
            None
        );
        assert_eq!(
            validators
                .get_etag(&project, "mentions:tX1:issue_comments:1")
                .unwrap()
                .as_deref(),
            Some("\"e3\""),
            "escaped LIKE prefix must treat `_` literally"
        );
        assert_eq!(
            validators
                .get_etag(&other, "mentions:t_1:issue_comments:1")
                .unwrap()
                .as_deref(),
            Some("\"e4\""),
            "prefix delete must scope to project"
        );

        validators
            .delete(&project, "mentions:tX1:issue_comments:1")
            .unwrap();
        assert_eq!(
            validators
                .get_etag(&project, "mentions:tX1:issue_comments:1")
                .unwrap(),
            None
        );
    }
}
