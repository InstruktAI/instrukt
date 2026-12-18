//! Runner-owned durable coordinates for current outside-contribution comparisons
//! and confirmed publications, stored in `read_heads` under
//! `subject_kind = 'contribution'` (`project/instrukt/spec/feature/work/state-database`).
//!
//! Stores only current comparison and confirmed publication coordinates — never
//! pending effects, model output, proposal text, or historical archives.
//! Exposes a transaction-scoped read (`current_contribution_offer_in_tx`) so
//! `work` verifies current offer currency during settlement without querying
//! runner tables directly.

use instrukt_core::ids::{CommitSha, ComparisonDigest, OfferId, ProjectSlug};
use instrukt_core::state_db::rusqlite::{OptionalExtension, Transaction, params};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::_read_heads::ReadSubjectKind;
use super::{RunnerState, StateError, db_path, invalid, sql};
use crate::interfaces::{CheckRunConclusion, CheckRunStatus};

/// Prefix for per-SHA published check-run records stored in `read_heads` under
/// [`ReadSubjectKind::Contribution`].
pub(crate) const CONTRIBUTION_CHECK_KEY_PREFIX: &str = "check:";

/// Retention window for per-SHA check records after a SHA is last seen as an
/// observed head (`project/instrukt/spec/feature/work/state-database`).
pub(crate) const CONTRIBUTION_CHECK_RETENTION: SignedDuration = SignedDuration::from_hours(30 * 24);

/// Whether a per-SHA check record's `last_seen_at` is strictly older than the
/// 30-day retention bound relative to `now`.
pub(crate) fn check_record_expired(last_seen_at: Timestamp, now: Timestamp) -> bool {
    now.duration_since(last_seen_at) > CONTRIBUTION_CHECK_RETENTION
}

/// Returns the `read_heads.subject_key` for one source PR's comparison and
/// publication coordinates.
pub fn contribution_observation_key(repository: &str, pull_request: u64) -> String {
    format!("{repository}#{pull_request}")
}

/// Returns the `read_heads.subject_key` for one `(repository, sha)` check-run
/// publication record.
pub(crate) fn contribution_check_key(repository: &str, sha: &CommitSha) -> String {
    format!("{CONTRIBUTION_CHECK_KEY_PREFIX}{repository}:{sha}")
}

/// Runner-owned state of the last `instrukt/contribution-bar` check publication
/// for one `(repository, sha)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum PublishedCheckState {
    /// GitHub confirmed `check_run_id` with this exact typed verdict and output.
    Confirmed {
        check_run_id: u64,
        status: CheckRunStatus,
        conclusion: Option<CheckRunConclusion>,
        title: String,
        summary: String,
    },
    /// A creation POST failed with a transient/unknown outcome (for example a
    /// 5xx or transport drop), so the next wake must list and correlate by
    /// verified App and `external_id` before writing.
    Uncertain,
}

/// Persisted per-SHA check-run publication record for one `(project, repository, sha)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PublishedContributionCheck {
    pub(crate) project: ProjectSlug,
    pub(crate) repository: String,
    pub(crate) head_sha: CommitSha,
    pub(crate) state: PublishedCheckState,
    pub(crate) last_seen_at: Timestamp,
}

impl PublishedContributionCheck {
    pub(crate) fn is_neutral(&self) -> bool {
        matches!(
            self.state,
            PublishedCheckState::Confirmed {
                status: CheckRunStatus::Completed,
                conclusion: Some(CheckRunConclusion::Neutral),
                ..
            }
        )
    }
}

/// Confirmed owner offer publication for one compared contribution state.
/// Stored atomically: every field is present or the whole offer is absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedOffer {
    pub offer_id: OfferId,
    pub comment_id: u64,
    pub comment_key: String,
    pub comment_url: Option<String>,
    pub published_at: Timestamp,
}

/// Current comparison and confirmed publication coordinates for one source PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionObservationRecord {
    pub project: ProjectSlug,
    pub repository: String,
    pub pull_request: u64,
    pub comparison_digest: ComparisonDigest,
    pub head_sha: CommitSha,
    pub comparison_base_sha: CommitSha,
    pub target_branch: String,
    pub source_url: String,
    pub contributor_login: String,
    pub bar_passed: bool,
    pub check_run_id: Option<u64>,
    pub offer: Option<PublishedOffer>,
    pub updated_at: Timestamp,
}

/// Verified current offer coordinates exposed to `work` inside a single
/// SQLite transaction during compare-and-set decision settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentContributionOffer {
    pub comparison_digest: ComparisonDigest,
    pub head_sha: CommitSha,
    pub comparison_base_sha: CommitSha,
    pub target_branch: String,
    pub source_url: String,
    pub contributor_login: String,
    pub offer: PublishedOffer,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredCoordinates {
    repository: String,
    pull_request: u64,
    comparison_digest: ComparisonDigest,
    comparison_base_sha: CommitSha,
    target_branch: String,
    source_url: String,
    contributor_login: String,
    bar_passed: bool,
    check_run_id: Option<u64>,
    offer: Option<PublishedOffer>,
}

fn decode_row(
    path: &std::path::Path,
    project: &ProjectSlug,
    head_raw: &str,
    observed_raw: &str,
    coords_json: &str,
) -> Result<ContributionObservationRecord, StateError> {
    let head_sha = CommitSha::parse(head_raw).map_err(|e| invalid(path, e))?;
    let updated_at = observed_raw
        .parse::<Timestamp>()
        .map_err(|e| invalid(path, e))?;
    let coords: StoredCoordinates =
        serde_json::from_str(coords_json).map_err(|e| invalid(path, e))?;
    if coords.pull_request == 0 {
        return Err(invalid(path, "contribution pull_request must be positive"));
    }
    Ok(ContributionObservationRecord {
        project: project.clone(),
        repository: coords.repository,
        pull_request: coords.pull_request,
        comparison_digest: coords.comparison_digest,
        head_sha,
        comparison_base_sha: coords.comparison_base_sha,
        target_branch: coords.target_branch,
        source_url: coords.source_url,
        contributor_login: coords.contributor_login,
        bar_passed: coords.bar_passed,
        check_run_id: coords.check_run_id,
        offer: coords.offer,
        updated_at,
    })
}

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
    let key = contribution_observation_key(repository, pull_request);
    let mut stmt = tx
        .prepare(
            "SELECT head, observed_at, contribution_coordinates
             FROM read_heads
             WHERE project = ?1 AND subject_kind = ?2 AND subject_key = ?3
               AND contribution_coordinates IS NOT NULL",
        )
        .map_err(&on_sql)?;
    let row: Option<(String, String, String)> = stmt
        .query_row(
            params![
                project.as_str(),
                ReadSubjectKind::Contribution.as_str(),
                key
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(&on_sql)?;
    let Some((head_raw, observed_raw, coords_json)) = row else {
        return Ok(None);
    };
    let record = decode_row(&path, project, &head_raw, &observed_raw, &coords_json)?;
    if !record.bar_passed {
        return Ok(None);
    }
    let Some(offer) = record.offer else {
        return Ok(None);
    };
    Ok(Some(CurrentContributionOffer {
        comparison_digest: record.comparison_digest,
        head_sha: record.head_sha,
        comparison_base_sha: record.comparison_base_sha,
        target_branch: record.target_branch,
        source_url: record.source_url,
        contributor_login: record.contributor_login,
        offer,
    }))
}

/// Lock-free read of all current contribution observations for a project.
pub fn load_project_contribution_observations(
    state: &RunnerState,
    project: &ProjectSlug,
) -> Result<Vec<ContributionObservationRecord>, StateError> {
    let loaded = state.read(|conn, path| {
        let on_sql = sql(path);
        let mut stmt = conn
            .prepare(
                "SELECT head, observed_at, contribution_coordinates
                 FROM read_heads
                 WHERE project = ?1 AND subject_kind = ?2
                   AND contribution_coordinates IS NOT NULL
                   AND subject_key NOT LIKE 'check:%'
                 ORDER BY subject_key",
            )
            .map_err(&on_sql)?;
        let rows = stmt
            .query_map(
                params![project.as_str(), ReadSubjectKind::Contribution.as_str()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .map_err(&on_sql)?;
        let mut out = Vec::new();
        for row in rows {
            let (head_raw, observed_raw, coords_json) = row.map_err(&on_sql)?;
            out.push(decode_row(
                path,
                project,
                &head_raw,
                &observed_raw,
                &coords_json,
            )?);
        }
        Ok(out)
    })?;
    Ok(loaded.unwrap_or_default())
}

/// Persists the current comparison and confirmed publication coordinates for
/// one source PR in `read_heads` in one short writer transaction.
pub fn upsert_contribution_observation(
    state: &RunnerState,
    record: &ContributionObservationRecord,
) -> Result<(), StateError> {
    let key = contribution_observation_key(&record.repository, record.pull_request);
    let coords = StoredCoordinates {
        repository: record.repository.clone(),
        pull_request: record.pull_request,
        comparison_digest: record.comparison_digest.clone(),
        comparison_base_sha: record.comparison_base_sha.clone(),
        target_branch: record.target_branch.clone(),
        source_url: record.source_url.clone(),
        contributor_login: record.contributor_login.clone(),
        bar_passed: record.bar_passed,
        check_run_id: record.check_run_id,
        offer: record.offer.clone(),
    };
    let coords_json =
        serde_json::to_string(&coords).map_err(|e| invalid(&state.home().state_db_file(), e))?;
    state.write(|tx| {
        let path = db_path(tx);
        let on_sql = sql(&path);
        tx.execute(
            "INSERT INTO read_heads (
                 project, subject_kind, subject_key, head, observed_at, contribution_coordinates
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (project, subject_kind, subject_key) DO UPDATE SET
                 head = excluded.head,
                 observed_at = excluded.observed_at,
                 contribution_coordinates = excluded.contribution_coordinates",
            params![
                record.project.as_str(),
                ReadSubjectKind::Contribution.as_str(),
                key,
                record.head_sha.as_str(),
                record.updated_at.to_string(),
                coords_json,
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
    let key = contribution_observation_key(repository, pull_request);
    state.write(|tx| {
        let path = db_path(tx);
        let on_sql = sql(&path);
        tx.execute(
            "DELETE FROM read_heads
             WHERE project = ?1 AND subject_kind = ?2 AND subject_key = ?3",
            params![
                project.as_str(),
                ReadSubjectKind::Contribution.as_str(),
                key
            ],
        )
        .map_err(&on_sql)?;
        Ok(())
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredCheckCoordinates {
    repository: String,
    state: PublishedCheckState,
}

fn decode_check_row(
    path: &std::path::Path,
    project: &ProjectSlug,
    head_raw: &str,
    observed_raw: &str,
    coords_json: &str,
) -> Result<PublishedContributionCheck, StateError> {
    let head_sha = CommitSha::parse(head_raw).map_err(|e| invalid(path, e))?;
    let last_seen_at = observed_raw
        .parse::<Timestamp>()
        .map_err(|e| invalid(path, e))?;
    let coords: StoredCheckCoordinates =
        serde_json::from_str(coords_json).map_err(|e| invalid(path, e))?;
    Ok(PublishedContributionCheck {
        project: project.clone(),
        repository: coords.repository,
        head_sha,
        state: coords.state,
        last_seen_at,
    })
}

/// Lock-free read of all per-SHA published check-run records for `project`.
pub(crate) fn load_project_contribution_checks(
    state: &RunnerState,
    project: &ProjectSlug,
) -> Result<Vec<PublishedContributionCheck>, StateError> {
    let loaded = state.read(|conn, path| {
        let on_sql = sql(path);
        let mut stmt = conn
            .prepare(
                "SELECT head, observed_at, contribution_coordinates
                 FROM read_heads
                 WHERE project = ?1 AND subject_kind = ?2
                   AND contribution_coordinates IS NOT NULL
                   AND subject_key LIKE 'check:%'
                 ORDER BY subject_key",
            )
            .map_err(&on_sql)?;
        let rows = stmt
            .query_map(
                params![project.as_str(), ReadSubjectKind::Contribution.as_str()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .map_err(&on_sql)?;
        let mut out = Vec::new();
        for row in rows {
            let (head_raw, observed_raw, coords_json) = row.map_err(&on_sql)?;
            out.push(decode_check_row(
                path,
                project,
                &head_raw,
                &observed_raw,
                &coords_json,
            )?);
        }
        Ok(out)
    })?;
    Ok(loaded.unwrap_or_default())
}

/// Persists a per-SHA check-run publication record in `read_heads` under
/// `subject_kind = 'contribution'` and key `check:<repository>:<sha>`.
pub(crate) fn upsert_contribution_check(
    state: &RunnerState,
    record: &PublishedContributionCheck,
) -> Result<(), StateError> {
    let key = contribution_check_key(&record.repository, &record.head_sha);
    let coords = StoredCheckCoordinates {
        repository: record.repository.clone(),
        state: record.state.clone(),
    };
    let coords_json =
        serde_json::to_string(&coords).map_err(|e| invalid(&state.home().state_db_file(), e))?;
    state.write(|tx| {
        let path = db_path(tx);
        let on_sql = sql(&path);
        tx.execute(
            "INSERT INTO read_heads (
                 project, subject_kind, subject_key, head, observed_at, contribution_coordinates
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (project, subject_kind, subject_key) DO UPDATE SET
                 head = excluded.head,
                 observed_at = excluded.observed_at,
                 contribution_coordinates = excluded.contribution_coordinates",
            params![
                record.project.as_str(),
                ReadSubjectKind::Contribution.as_str(),
                key,
                record.head_sha.as_str(),
                record.last_seen_at.to_string(),
                coords_json,
            ],
        )
        .map_err(&on_sql)?;
        Ok(())
    })
}

/// Refreshes `observed_at` (`last_seen_at`) in one short writer transaction for
/// every currently observed per-SHA check record so the 30-day retention window
/// is measured from when each SHA was last seen as an observed head.
pub(crate) fn touch_contribution_checks_last_seen(
    state: &RunnerState,
    project: &ProjectSlug,
    repository: &str,
    shas: &[CommitSha],
    now: Timestamp,
) -> Result<(), StateError> {
    if shas.is_empty() {
        return Ok(());
    }
    let observed_at = now.to_string();
    state.write(|tx| {
        let path = db_path(tx);
        let on_sql = sql(&path);
        let mut stmt = tx
            .prepare(
                "UPDATE read_heads
                 SET observed_at = ?4
                 WHERE project = ?1 AND subject_kind = ?2 AND subject_key = ?3",
            )
            .map_err(&on_sql)?;
        for sha in shas {
            let key = contribution_check_key(repository, sha);
            stmt.execute(params![
                project.as_str(),
                ReadSubjectKind::Contribution.as_str(),
                key,
                &observed_at,
            ])
            .map_err(&on_sql)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_record_at_exact_thirty_day_bound_is_retained() -> Result<(), Box<dyn std::error::Error>>
    {
        let last_seen: Timestamp = "2026-12-17T10:00:00Z".parse()?;
        let at_bound = last_seen + CONTRIBUTION_CHECK_RETENTION;
        assert!(!check_record_expired(last_seen, at_bound));
        Ok(())
    }

    #[test]
    fn check_record_past_thirty_day_bound_is_expired() -> Result<(), Box<dyn std::error::Error>> {
        let last_seen: Timestamp = "2026-12-17T10:00:00Z".parse()?;
        let past_bound = last_seen + CONTRIBUTION_CHECK_RETENTION + SignedDuration::from_secs(1);
        assert!(check_record_expired(last_seen, past_bound));
        Ok(())
    }
}
