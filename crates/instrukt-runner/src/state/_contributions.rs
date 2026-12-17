//! Runner-owned durable coordinates for current outside-contribution comparisons
//! and confirmed publications (`contribution_observations` in `state/instrukt.db`).
//!
//! Stores only current comparison and confirmed publication coordinates — never
//! pending effects, model output, proposal text, or historical archives.
//! Exposes a transaction-scoped read (`current_contribution_offer_in_tx`) so
//! `work` verifies current offer currency during settlement without querying
//! runner tables directly.

use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::state_db::rusqlite::{OptionalExtension, Transaction, params};
use jiff::Timestamp;

use super::{RunnerState, StateError, db_path, invalid, sql};

/// Current comparison and confirmed publication coordinates for one source PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionObservationRecord {
    pub project: ProjectSlug,
    pub repository: String,
    pub pull_request: u64,
    pub comparison_digest: String,
    pub head_sha: CommitSha,
    pub comparison_base_sha: CommitSha,
    pub target_branch: String,
    pub source_url: String,
    pub contributor_login: String,
    pub bar_passed: bool,
    pub check_run_id: Option<u64>,
    pub offer_id: Option<String>,
    pub offer_comment_id: Option<u64>,
    pub offer_comment_key: Option<String>,
    pub offer_comment_url: Option<String>,
    pub offer_published_at: Option<Timestamp>,
    pub updated_at: Timestamp,
}

/// Verified current offer coordinates exposed to `work` inside a single
/// SQLite transaction during compare-and-set decision settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentContributionOffer {
    pub comparison_digest: String,
    pub head_sha: CommitSha,
    pub comparison_base_sha: CommitSha,
    pub target_branch: String,
    pub source_url: String,
    pub contributor_login: String,
    pub offer_id: String,
    pub offer_comment_id: u64,
    pub offer_comment_key: String,
    pub offer_comment_url: Option<String>,
    pub offer_published_at: Timestamp,
}

fn parse_u64_id(path: &std::path::Path, field: &str, value: i64) -> Result<u64, StateError> {
    u64::try_from(value).map_err(|_| invalid(path, format!("negative {field} `{value}`")))
}

fn decode_row(
    path: &std::path::Path,
    row: &instrukt_core::state_db::rusqlite::Row<'_>,
) -> Result<ContributionObservationRecord, StateError> {
    let on_sql = sql(path);
    let project_raw: String = row.get(0).map_err(&on_sql)?;
    let repository: String = row.get(1).map_err(&on_sql)?;
    let pull_raw: i64 = row.get(2).map_err(&on_sql)?;
    let comparison_digest: String = row.get(3).map_err(&on_sql)?;
    let head_raw: String = row.get(4).map_err(&on_sql)?;
    let base_raw: String = row.get(5).map_err(&on_sql)?;
    let target_branch: String = row.get(6).map_err(&on_sql)?;
    let source_url: String = row.get(7).map_err(&on_sql)?;
    let contributor_login: String = row.get(8).map_err(&on_sql)?;
    let bar_passed_raw: i64 = row.get(9).map_err(&on_sql)?;
    let check_run_raw: Option<i64> = row.get(10).map_err(&on_sql)?;
    let offer_id: Option<String> = row.get(11).map_err(&on_sql)?;
    let offer_comment_raw: Option<i64> = row.get(12).map_err(&on_sql)?;
    let offer_comment_key: Option<String> = row.get(13).map_err(&on_sql)?;
    let offer_comment_url: Option<String> = row.get(14).map_err(&on_sql)?;
    let offer_published_raw: Option<String> = row.get(15).map_err(&on_sql)?;
    let updated_raw: String = row.get(16).map_err(&on_sql)?;

    Ok(ContributionObservationRecord {
        project: ProjectSlug::parse(&project_raw).map_err(|e| invalid(path, e))?,
        repository,
        pull_request: parse_u64_id(path, "pull_request", pull_raw)?,
        comparison_digest,
        head_sha: CommitSha::parse(&head_raw).map_err(|e| invalid(path, e))?,
        comparison_base_sha: CommitSha::parse(&base_raw).map_err(|e| invalid(path, e))?,
        target_branch,
        source_url,
        contributor_login,
        bar_passed: bar_passed_raw != 0,
        check_run_id: check_run_raw
            .map(|v| parse_u64_id(path, "check_run_id", v))
            .transpose()?,
        offer_id,
        offer_comment_id: offer_comment_raw
            .map(|v| parse_u64_id(path, "offer_comment_id", v))
            .transpose()?,
        offer_comment_key,
        offer_comment_url,
        offer_published_at: offer_published_raw
            .as_deref()
            .map(|s| s.parse::<Timestamp>().map_err(|e| invalid(path, e)))
            .transpose()?,
        updated_at: updated_raw
            .parse::<Timestamp>()
            .map_err(|e| invalid(path, e))?,
    })
}

const SELECT_COLUMNS: &str = "project, repository, pull_request, comparison_digest, head_sha, \
    comparison_base_sha, target_branch, source_url, contributor_login, bar_passed, \
    check_run_id, offer_id, offer_comment_id, offer_comment_key, offer_comment_url, \
    offer_published_at, updated_at";

/// Transaction-scoped lookup of the current confirmed offer for one source PR,
/// for `work`'s compare-and-set settlement inside `Session::commit_with`.
///
/// Returns `Ok(None)` if no observation exists, the mechanical bar did not
/// pass, or no offer publication has been confirmed yet.
pub fn current_contribution_offer_in_tx(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    repository: &str,
    pull_request: u64,
) -> Result<Option<CurrentContributionOffer>, StateError> {
    let path = db_path(tx);
    let on_sql = sql(&path);
    let pull_i64 = i64::try_from(pull_request)
        .map_err(|_| invalid(&path, format!("pull_request out of range: {pull_request}")))?;
    let mut stmt = tx
        .prepare(&format!(
            "SELECT {SELECT_COLUMNS}
             FROM contribution_observations
             WHERE project = ?1 AND repository = ?2 AND pull_request = ?3"
        ))
        .map_err(&on_sql)?;
    let row = stmt
        .query_row(params![project.as_str(), repository, pull_i64], |r| {
            Ok(decode_row(&path, r))
        })
        .optional()
        .map_err(&on_sql)?;
    let Some(record) = row.transpose()? else {
        return Ok(None);
    };
    if !record.bar_passed {
        return Ok(None);
    }
    let (Some(offer_id), Some(offer_comment_id), Some(offer_comment_key), Some(offer_published_at)) = (
        record.offer_id,
        record.offer_comment_id,
        record.offer_comment_key,
        record.offer_published_at,
    ) else {
        return Ok(None);
    };
    Ok(Some(CurrentContributionOffer {
        comparison_digest: record.comparison_digest,
        head_sha: record.head_sha,
        comparison_base_sha: record.comparison_base_sha,
        target_branch: record.target_branch,
        source_url: record.source_url,
        contributor_login: record.contributor_login,
        offer_id,
        offer_comment_id,
        offer_comment_key,
        offer_comment_url: record.offer_comment_url,
        offer_published_at,
    }))
}

/// Lock-free read of one current contribution observation.
pub fn load_contribution_observation(
    state: &RunnerState,
    project: &ProjectSlug,
    repository: &str,
    pull_request: u64,
) -> Result<Option<ContributionObservationRecord>, StateError> {
    let pull_i64 = i64::try_from(pull_request).map_err(|_| {
        invalid(
            &state.home().state_db_file(),
            format!("pull_request out of range: {pull_request}"),
        )
    })?;
    let found = state.read(|conn, path| {
        let on_sql = sql(path);
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {SELECT_COLUMNS}
                 FROM contribution_observations
                 WHERE project = ?1 AND repository = ?2 AND pull_request = ?3"
            ))
            .map_err(&on_sql)?;
        stmt.query_row(params![project.as_str(), repository, pull_i64], |r| {
            Ok(decode_row(path, r))
        })
        .optional()
        .map_err(&on_sql)?
        .transpose()
    })?;
    Ok(found.flatten())
}

/// Lock-free read of all current contribution observations for a project.
pub fn load_project_contribution_observations(
    state: &RunnerState,
    project: &ProjectSlug,
) -> Result<Vec<ContributionObservationRecord>, StateError> {
    let loaded = state.read(|conn, path| {
        let on_sql = sql(path);
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {SELECT_COLUMNS}
                 FROM contribution_observations
                 WHERE project = ?1
                 ORDER BY repository, pull_request"
            ))
            .map_err(&on_sql)?;
        let rows = stmt
            .query_map(params![project.as_str()], |r| Ok(decode_row(path, r)))
            .map_err(&on_sql)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(&on_sql)??);
        }
        Ok(out)
    })?;
    Ok(loaded.unwrap_or_default())
}

/// Persists the current comparison and confirmed publication coordinates for
/// one source PR in one short writer transaction.
pub fn upsert_contribution_observation(
    state: &RunnerState,
    record: &ContributionObservationRecord,
) -> Result<(), StateError> {
    state.write(|tx| {
        let path = db_path(tx);
        let on_sql = sql(&path);
        let pull_i64 = i64::try_from(record.pull_request).map_err(|_| {
            invalid(
                &path,
                format!("pull_request out of range: {}", record.pull_request),
            )
        })?;
        let check_run_i64 = record
            .check_run_id
            .map(|id| {
                i64::try_from(id)
                    .map_err(|_| invalid(&path, format!("check_run_id out of range: {id}")))
            })
            .transpose()?;
        let offer_comment_i64 = record
            .offer_comment_id
            .map(|id| {
                i64::try_from(id)
                    .map_err(|_| invalid(&path, format!("offer_comment_id out of range: {id}")))
            })
            .transpose()?;
        tx.execute(
            "INSERT INTO contribution_observations (
                 project, repository, pull_request, comparison_digest, head_sha,
                 comparison_base_sha, target_branch, source_url, contributor_login,
                 bar_passed, check_run_id, offer_id, offer_comment_id, offer_comment_key,
                 offer_comment_url, offer_published_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT (project, repository, pull_request) DO UPDATE SET
                 comparison_digest = excluded.comparison_digest,
                 head_sha = excluded.head_sha,
                 comparison_base_sha = excluded.comparison_base_sha,
                 target_branch = excluded.target_branch,
                 source_url = excluded.source_url,
                 contributor_login = excluded.contributor_login,
                 bar_passed = excluded.bar_passed,
                 check_run_id = excluded.check_run_id,
                 offer_id = excluded.offer_id,
                 offer_comment_id = excluded.offer_comment_id,
                 offer_comment_key = excluded.offer_comment_key,
                 offer_comment_url = excluded.offer_comment_url,
                 offer_published_at = excluded.offer_published_at,
                 updated_at = excluded.updated_at",
            params![
                record.project.as_str(),
                record.repository,
                pull_i64,
                record.comparison_digest,
                record.head_sha.as_str(),
                record.comparison_base_sha.as_str(),
                record.target_branch,
                record.source_url,
                record.contributor_login,
                i64::from(record.bar_passed),
                check_run_i64,
                record.offer_id,
                offer_comment_i64,
                record.offer_comment_key,
                record.offer_comment_url,
                record.offer_published_at.map(|ts| ts.to_string()),
                record.updated_at.to_string(),
            ],
        )
        .map_err(&on_sql)?;
        Ok(())
    })
}

/// Removes the current observation row for a source PR that is no longer active
/// (closed, merged, draft, or settled).
pub fn delete_contribution_observation(
    state: &RunnerState,
    project: &ProjectSlug,
    repository: &str,
    pull_request: u64,
) -> Result<(), StateError> {
    state.write(|tx| {
        let path = db_path(tx);
        let on_sql = sql(&path);
        let pull_i64 = i64::try_from(pull_request)
            .map_err(|_| invalid(&path, format!("pull_request out of range: {pull_request}")))?;
        tx.execute(
            "DELETE FROM contribution_observations
             WHERE project = ?1 AND repository = ?2 AND pull_request = ?3",
            params![project.as_str(), repository, pull_i64],
        )
        .map_err(&on_sql)?;
        Ok(())
    })
}
