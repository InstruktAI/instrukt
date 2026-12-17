//! Work-owned SQLite persistence helpers for `contribution_settlements`
//! (`project/instrukt/spec/feature/work/state-database`).

use std::path::Path;

use instrukt_core::ids::CommitSha;
use instrukt_core::state_db::StateDbError;
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, params};
use jiff::Timestamp;

use super::_error::WorkError;
use super::_model::TodoRecord;
use crate::evidence::{AdoptedContribution, ContentDigest};

fn invalid(path: &Path, message: impl Into<String>) -> WorkError {
    WorkError::from(StateDbError::Invalid {
        path: path.to_path_buf(),
        message: message.into(),
    })
}

/// Hydrates the adopted outside-contribution provenance bound to `todo_id`,
/// when this todo was created by adopting an outside pull request.
pub(super) fn load_adopted_contribution(
    conn: &Connection,
    path: &Path,
    todo_id: &str,
) -> Result<Option<AdoptedContribution>, WorkError> {
    let on_sql = StateDbError::sqlite(path);
    type Row = (
        String,
        i64,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
        Option<String>,
    );
    let row: Option<Row> = conn
        .query_row(
            "SELECT repository, pull_request, source_url, offer_id, comparison_digest,
                    head_sha, comparison_base_sha, target_branch, contributor_login,
                    owner_actor, decision_comment_key, decision_comment_url,
                    decision_writers, decided_at, input_digest
             FROM contribution_settlements
             WHERE todo_id = ?1 AND decision = 'adopt'",
            params![todo_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                    r.get(13)?,
                    r.get(14)?,
                ))
            },
        )
        .optional()
        .map_err(&on_sql)?;
    let Some((
        repository,
        pull_raw,
        source_url,
        offer_id,
        comparison_digest,
        head_raw,
        base_raw,
        target_branch,
        contributor_login,
        owner_actor,
        decision_comment_key,
        decision_comment_url,
        writers_json,
        decided_at_raw,
        input_digest_raw,
    )) = row
    else {
        return Ok(None);
    };
    let pull_request = u64::try_from(pull_raw)
        .map_err(|_| invalid(path, format!("invalid pull_request `{pull_raw}`")))?;
    let head = CommitSha::parse(&head_raw).map_err(|e| invalid(path, e.to_string()))?;
    let comparison_base = CommitSha::parse(&base_raw).map_err(|e| invalid(path, e.to_string()))?;
    let decision_writers: Vec<String> =
        serde_json::from_str(&writers_json).map_err(|e| invalid(path, e.to_string()))?;
    let decided_at: Timestamp = decided_at_raw
        .parse()
        .map_err(|e: jiff::Error| invalid(path, e.to_string()))?;
    let input_digest = ContentDigest::new(
        input_digest_raw
            .ok_or_else(|| invalid(path, "adopted contribution missing input_digest"))?,
    );
    Ok(Some(AdoptedContribution {
        repository,
        pull_request,
        source_url,
        offer_id,
        comparison_digest: ContentDigest::new(comparison_digest),
        head,
        comparison_base,
        target_branch,
        contributor_login,
        owner_actor,
        decision_comment_key,
        decision_comment_url,
        decision_writers,
        decided_at,
        input_digest,
    }))
}

/// Ensures an adopted todo's `contribution_settlements` row exists inside the
/// active writer transaction, preserving any existing custody or receipt columns
/// on conflict while enforcing the unique `(project, repository, pull_request)`
/// and `todo_id` constraints.
pub(super) fn save_adopted_contribution(
    tx: &Connection,
    path: &Path,
    record: &TodoRecord,
) -> Result<(), WorkError> {
    let Some(adopted) = &record.adopted_contribution else {
        return Ok(());
    };
    let on_sql = StateDbError::sqlite(path);
    let pull_i64 = i64::try_from(adopted.pull_request).map_err(|_| {
        invalid(
            path,
            format!("pull_request out of range: {}", adopted.pull_request),
        )
    })?;
    let writers_json = serde_json::to_string(&adopted.decision_writers)
        .map_err(|e| invalid(path, e.to_string()))?;
    let decided_at = adopted.decided_at.to_string();
    tx.execute(
        "INSERT INTO contribution_settlements (
             project, repository, pull_request, decision, offer_id, comparison_digest,
             head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
             owner_actor, decision_comment_key, decision_comment_url, decision_writers,
             decided_at, todo_id, input_digest, updated_at
         ) VALUES (?1, ?2, ?3, 'adopt', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
         ON CONFLICT (project, repository, pull_request) DO NOTHING",
        params![
            record.project.as_str(),
            adopted.repository,
            pull_i64,
            adopted.offer_id,
            adopted.comparison_digest.as_str(),
            adopted.head.as_str(),
            adopted.comparison_base.as_str(),
            adopted.target_branch,
            adopted.source_url,
            adopted.contributor_login,
            adopted.owner_actor,
            adopted.decision_comment_key,
            adopted.decision_comment_url,
            writers_json,
            decided_at,
            record.id.as_str(),
            adopted.input_digest.as_str(),
            decided_at,
        ],
    )
    .map_err(&on_sql)?;
    Ok(())
}
