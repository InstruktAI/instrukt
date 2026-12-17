//! Work-owned SQLite persistence helpers for `contribution_settlements` and
//! `contribution_action_cursors` (`project/instrukt/spec/feature/work/state-database`).

use std::path::Path;

use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, Transaction, params};
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};
use instrukt_runner::state::{RunnerState, StateError};
use instrukt_runner::validators::RequestValidators;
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

fn map_runner_state_error(err: StateError) -> WorkError {
    match err {
        StateError::Db(db) => WorkError::StateDb(db),
        StateError::Fs(fs) => WorkError::Fs(fs),
        StateError::Symlink { path } => WorkError::Symlink { path },
        StateError::Read { path, source } => WorkError::Io { path, source },
        StateError::InvalidFile { path, message } => {
            WorkError::StateDb(StateDbError::invalid(&path, message))
        }
    }
}

/// Persisted chronological watermark for one outside PR's discussion action reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActionCursor {
    pub last_comment_key: String,
    pub last_comment_at: String,
}

/// Settled decision recorded in `contribution_settlements`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettlementDecision {
    Adopt,
    Decline,
}

impl SettlementDecision {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "adopt" => Some(Self::Adopt),
            "decline" => Some(Self::Decline),
            _ => None,
        }
    }
}

/// Outward disposition reflection state for one settled outside PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DispositionState {
    Pending,
    Noticed,
    Closed,
    Delivered,
}

impl DispositionState {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "noticed" => Some(Self::Noticed),
            "closed" => Some(Self::Closed),
            "delivered" => Some(Self::Delivered),
            _ => None,
        }
    }
}

/// Complete row from `contribution_settlements`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ContributionSettlementRecord {
    pub project: ProjectSlug,
    pub repository: String,
    pub pull_request: u64,
    pub decision: SettlementDecision,
    pub offer_id: String,
    pub comparison_digest: String,
    pub head_sha: CommitSha,
    pub comparison_base_sha: CommitSha,
    pub target_branch: String,
    pub source_url: String,
    pub contributor_login: String,
    pub owner_actor: String,
    pub decision_comment_key: String,
    pub decision_comment_url: Option<String>,
    pub decision_writers: Vec<String>,
    pub decided_at: Timestamp,
    pub todo_id: Option<String>,
    pub input_digest: Option<String>,
    pub pin_ref: Option<String>,
    pub pin_released_at: Option<Timestamp>,
    pub disposition_state: DispositionState,
    pub notice_comment_id: Option<u64>,
    pub notice_comment_url: Option<String>,
    pub delivery_commit: Option<CommitSha>,
    pub delivery_comment_id: Option<u64>,
    pub closed_at: Option<Timestamp>,
    pub updated_at: Timestamp,
}

/// Inputs for recording a `decline` settlement inside a transaction.
pub(crate) struct DeclineSettlementInput<'a> {
    pub project: &'a ProjectSlug,
    pub repository: &'a str,
    pub pull_request: u64,
    pub offer_id: &'a str,
    pub comparison_digest: &'a str,
    pub head_sha: &'a CommitSha,
    pub comparison_base_sha: &'a CommitSha,
    pub target_branch: &'a str,
    pub source_url: &'a str,
    pub contributor_login: &'a str,
    pub owner_actor: &'a str,
    pub decision_comment_key: &'a str,
    pub decision_comment_url: Option<&'a str>,
    pub decision_writers: &'a [String],
    pub decided_at: Timestamp,
    pub now: Timestamp,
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
/// active writer transaction, preserving custody/receipt columns on ordinary
/// re-saves of the same `todo_id` while refusing any duplicate settlement for
/// a different todo or prior decline.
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
    let existing: Option<(String, Option<String>)> = tx
        .query_row(
            "SELECT decision, todo_id FROM contribution_settlements
             WHERE project = ?1 AND repository = ?2 AND pull_request = ?3",
            params![record.project.as_str(), adopted.repository, pull_i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(&on_sql)?;
    if let Some((decision, todo_id)) = existing {
        if decision == "adopt" && todo_id.as_deref() == Some(record.id.as_str()) {
            return Ok(());
        }
        return Err(WorkError::refused(format!(
            "outside pull request #{} on `{}` is already settled",
            adopted.pull_request, adopted.repository
        )));
    }
    let writers_json = serde_json::to_string(&adopted.decision_writers)
        .map_err(|e| invalid(path, e.to_string()))?;
    let decided_at = adopted.decided_at.to_string();
    tx.execute(
        "INSERT INTO contribution_settlements (
             project, repository, pull_request, decision, offer_id, comparison_digest,
             head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
             owner_actor, decision_comment_key, decision_comment_url, decision_writers,
             decided_at, todo_id, input_digest, updated_at
         ) VALUES (?1, ?2, ?3, 'adopt', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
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

/// Inputs for finalizing an adoption settlement's Git custody pin inside the
/// same transaction that created the adopted todo.
pub(crate) struct FinalizeAdoptionInput<'a> {
    pub project: &'a ProjectSlug,
    pub repository: &'a str,
    pub pull_request: u64,
    pub todo_id: &'a str,
    pub pin_ref: &'a str,
    pub now: Timestamp,
}

/// Records the local Git custody pin on an adoption settlement row inside the
/// same transaction that created the adopted todo, and retires the spent
/// runner observation row.
pub(crate) fn finalize_adoption_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    input: &FinalizeAdoptionInput<'_>,
) -> Result<(), WorkError> {
    let on_sql = StateDbError::sqlite(path);
    let pull_i64 = i64::try_from(input.pull_request).map_err(|_| {
        invalid(
            path,
            format!("pull_request out of range: {}", input.pull_request),
        )
    })?;
    let updated = tx
        .execute(
            "UPDATE contribution_settlements
             SET pin_ref = ?4, updated_at = ?5
             WHERE project = ?1 AND repository = ?2 AND pull_request = ?3
               AND decision = 'adopt' AND todo_id = ?6",
            params![
                input.project.as_str(),
                input.repository,
                pull_i64,
                input.pin_ref,
                input.now.to_string(),
                input.todo_id,
            ],
        )
        .map_err(&on_sql)?;
    if updated != 1 {
        return Err(WorkError::refused(format!(
            "adoption settlement row for pull request #{} was not bound to todo `{}`",
            input.pull_request, input.todo_id
        )));
    }
    tx.execute(
        "DELETE FROM contribution_observations
         WHERE project = ?1 AND repository = ?2 AND pull_request = ?3",
        params![input.project.as_str(), input.repository, pull_i64],
    )
    .map_err(&on_sql)?;
    Ok(())
}

/// Atomically records a `decline` settlement (with `todo_id = NULL`) inside an
/// active writer transaction, refusing any duplicate settlement for the source
/// pull request and removing the spent runner observation row.
pub(crate) fn insert_decline_settlement_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    input: &DeclineSettlementInput<'_>,
) -> Result<(), WorkError> {
    let on_sql = StateDbError::sqlite(path);
    let pull_i64 = i64::try_from(input.pull_request).map_err(|_| {
        invalid(
            path,
            format!("pull_request out of range: {}", input.pull_request),
        )
    })?;
    let already_settled: Option<String> = tx
        .query_row(
            "SELECT decision FROM contribution_settlements
             WHERE project = ?1 AND repository = ?2 AND pull_request = ?3",
            params![input.project.as_str(), input.repository, pull_i64],
            |r| r.get(0),
        )
        .optional()
        .map_err(&on_sql)?;
    if already_settled.is_some() {
        return Err(WorkError::refused(format!(
            "outside pull request #{} on `{}` is already settled",
            input.pull_request, input.repository
        )));
    }
    let writers_json =
        serde_json::to_string(input.decision_writers).map_err(|e| invalid(path, e.to_string()))?;
    tx.execute(
        "INSERT INTO contribution_settlements (
             project, repository, pull_request, decision, offer_id, comparison_digest,
             head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
             owner_actor, decision_comment_key, decision_comment_url, decision_writers,
             decided_at, todo_id, input_digest, disposition_state, updated_at
         ) VALUES (?1, ?2, ?3, 'decline', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, NULL, NULL, 'pending', ?16)",
        params![
            input.project.as_str(),
            input.repository,
            pull_i64,
            input.offer_id,
            input.comparison_digest,
            input.head_sha.as_str(),
            input.comparison_base_sha.as_str(),
            input.target_branch,
            input.source_url,
            input.contributor_login,
            input.owner_actor,
            input.decision_comment_key,
            input.decision_comment_url,
            writers_json,
            input.decided_at.to_string(),
            input.now.to_string(),
        ],
    )
    .map_err(&on_sql)?;
    tx.execute(
        "DELETE FROM contribution_observations
         WHERE project = ?1 AND repository = ?2 AND pull_request = ?3",
        params![input.project.as_str(), input.repository, pull_i64],
    )
    .map_err(&on_sql)?;
    Ok(())
}

/// Lock-free indexed query of outstanding contribution settlements for `project`
/// (`disposition_state NOT IN ('closed', 'delivered')`), backed by
/// `contribution_settlements_outstanding`.
pub(crate) fn load_outstanding_settlements(
    home: &Home,
    project: &ProjectSlug,
) -> Result<Vec<ContributionSettlementRecord>, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(Vec::new());
    };
    let path = home.state_db_file();
    let on_sql = StateDbError::sqlite(&path);
    let mut stmt = db
        .conn()
        .prepare(
            "SELECT project, repository, pull_request, decision, offer_id, comparison_digest,
                    head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
                    owner_actor, decision_comment_key, decision_comment_url, decision_writers,
                    decided_at, todo_id, input_digest, pin_ref, pin_released_at,
                    disposition_state, notice_comment_id, notice_comment_url, delivery_commit,
                    delivery_comment_id, closed_at, updated_at
             FROM contribution_settlements
             WHERE project = ?1 AND disposition_state NOT IN ('closed', 'delivered')
             ORDER BY decided_at ASC, pull_request ASC",
        )
        .map_err(&on_sql)?;
    let rows = stmt
        .query_map(params![project.as_str()], |r| {
            Ok(decode_settlement_row(&path, r))
        })
        .map_err(&on_sql)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(&on_sql)??);
    }
    Ok(out)
}

/// Records that an adoption notice was posted (or reconciled) on the source PR.
pub(crate) fn mark_settlement_noticed(
    home: &Home,
    project: &ProjectSlug,
    repository: &str,
    pull_request: u64,
    comment_id: u64,
    comment_url: &str,
    now: Timestamp,
) -> Result<(), WorkError> {
    let path = home.state_db_file();
    let on_sql = StateDbError::sqlite(&path);
    let pull_i64 = i64::try_from(pull_request)
        .map_err(|_| invalid(&path, format!("pull_request out of range: {pull_request}")))?;
    let comment_i64 = i64::try_from(comment_id)
        .map_err(|_| invalid(&path, format!("comment_id out of range: {comment_id}")))?;
    let mut db = StateDb::open(home)?;
    let tx = db.transaction()?;
    tx.execute(
        "UPDATE contribution_settlements
         SET disposition_state = 'noticed',
             notice_comment_id = ?4,
             notice_comment_url = ?5,
             updated_at = ?6
         WHERE project = ?1 AND repository = ?2 AND pull_request = ?3
           AND disposition_state = 'pending'",
        params![
            project.as_str(),
            repository,
            pull_i64,
            comment_i64,
            comment_url,
            now.to_string(),
        ],
    )
    .map_err(&on_sql)?;
    tx.commit().map_err(&on_sql)?;
    Ok(())
}

/// Records that a declined source PR was noticed and closed (or observed
/// already closed) for the settled head.
pub(crate) fn mark_settlement_closed(
    home: &Home,
    project: &ProjectSlug,
    repository: &str,
    pull_request: u64,
    comment_id: u64,
    comment_url: &str,
    now: Timestamp,
) -> Result<(), WorkError> {
    let path = home.state_db_file();
    let on_sql = StateDbError::sqlite(&path);
    let pull_i64 = i64::try_from(pull_request)
        .map_err(|_| invalid(&path, format!("pull_request out of range: {pull_request}")))?;
    let comment_i64 = i64::try_from(comment_id)
        .map_err(|_| invalid(&path, format!("comment_id out of range: {comment_id}")))?;
    let now_str = now.to_string();
    let mut db = StateDb::open(home)?;
    let tx = db.transaction()?;
    tx.execute(
        "UPDATE contribution_settlements
         SET disposition_state = 'closed',
             notice_comment_id = COALESCE(notice_comment_id, ?4),
             notice_comment_url = COALESCE(notice_comment_url, ?5),
             closed_at = COALESCE(closed_at, ?6),
             updated_at = ?6
         WHERE project = ?1 AND repository = ?2 AND pull_request = ?3
           AND decision = 'decline'",
        params![
            project.as_str(),
            repository,
            pull_i64,
            comment_i64,
            comment_url,
            now_str,
        ],
    )
    .map_err(&on_sql)?;
    tx.commit().map_err(&on_sql)?;
    Ok(())
}

/// Parameters for recording a delivered adoption disposition in SQLite.
pub(crate) struct DeliveryDispositionUpdate<'a> {
    pub project: &'a ProjectSlug,
    pub repository: &'a str,
    pub pull_request: u64,
    pub delivery_commit: &'a CommitSha,
    pub delivery_comment_id: u64,
    pub now: Timestamp,
}

/// Records that an adopted source PR received its delivery link and closed.
pub(crate) fn mark_settlement_delivered(
    home: &Home,
    update: &DeliveryDispositionUpdate<'_>,
) -> Result<(), WorkError> {
    let path = home.state_db_file();
    let on_sql = StateDbError::sqlite(&path);
    let pull_i64 = i64::try_from(update.pull_request).map_err(|_| {
        invalid(
            &path,
            format!("pull_request out of range: {}", update.pull_request),
        )
    })?;
    let comment_i64 = i64::try_from(update.delivery_comment_id).map_err(|_| {
        invalid(
            &path,
            format!("comment_id out of range: {}", update.delivery_comment_id),
        )
    })?;
    let now_str = update.now.to_string();
    let mut db = StateDb::open(home)?;
    let tx = db.transaction()?;
    tx.execute(
        "UPDATE contribution_settlements
         SET disposition_state = 'delivered',
             delivery_commit = ?4,
             delivery_comment_id = ?5,
             closed_at = COALESCE(closed_at, ?6),
             updated_at = ?6
         WHERE project = ?1 AND repository = ?2 AND pull_request = ?3
           AND decision = 'adopt'",
        params![
            update.project.as_str(),
            update.repository,
            pull_i64,
            update.delivery_commit.as_str(),
            comment_i64,
            now_str,
        ],
    )
    .map_err(&on_sql)?;
    tx.commit().map_err(&on_sql)?;
    Ok(())
}

/// Clears a superseded `decline` settlement when a newer push arrived on the
/// source PR before closure completed (or overtook a racing close that was
/// reopened), returning the source PR to fresh intake.
pub(crate) fn reopen_superseded_decline(
    home: &Home,
    project: &ProjectSlug,
    repository: &str,
    pull_request: u64,
    expected_head: &CommitSha,
) -> Result<(), WorkError> {
    let path = home.state_db_file();
    let on_sql = StateDbError::sqlite(&path);
    let pull_i64 = i64::try_from(pull_request)
        .map_err(|_| invalid(&path, format!("pull_request out of range: {pull_request}")))?;
    let mut db = StateDb::open(home)?;
    let tx = db.transaction()?;
    tx.execute(
        "DELETE FROM contribution_settlements
         WHERE project = ?1 AND repository = ?2 AND pull_request = ?3
           AND decision = 'decline' AND head_sha = ?4",
        params![
            project.as_str(),
            repository,
            pull_i64,
            expected_head.as_str()
        ],
    )
    .map_err(&on_sql)?;
    tx.commit().map_err(&on_sql)?;
    Ok(())
}

/// Lock-free read of `(comparison_base_sha, head_sha)` commit ranges for every
/// adopted outside contribution in `project`. Used to exclude imported
/// contributor commits from `Session:` trailer attribution while keeping local
/// writer checks intact.
pub(crate) fn adopted_ranges_for_project(
    home: &Home,
    project: &ProjectSlug,
) -> Result<Vec<(CommitSha, CommitSha)>, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(Vec::new());
    };
    let path = home.state_db_file();
    let on_sql = StateDbError::sqlite(&path);
    let mut stmt = db
        .conn()
        .prepare(
            "SELECT comparison_base_sha, head_sha
             FROM contribution_settlements
             WHERE project = ?1 AND decision = 'adopt'",
        )
        .map_err(&on_sql)?;
    let rows = stmt
        .query_map(params![project.as_str()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(&on_sql)?;
    let mut out = Vec::new();
    for row in rows {
        let (base_raw, head_raw) = row.map_err(&on_sql)?;
        let base = CommitSha::parse(&base_raw).map_err(|e| invalid(&path, e.to_string()))?;
        let head = CommitSha::parse(&head_raw).map_err(|e| invalid(&path, e.to_string()))?;
        out.push((base, head));
    }
    Ok(out)
}

/// Lock-free read of the adoption settlement row bound to one `todo_id`.
pub(crate) fn load_settlement_for_todo(
    home: &Home,
    todo_id: &str,
) -> Result<Option<ContributionSettlementRecord>, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(None);
    };
    let path = home.state_db_file();
    let on_sql = StateDbError::sqlite(&path);
    db.conn()
        .query_row(
            "SELECT project, repository, pull_request, decision, offer_id, comparison_digest,
                    head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
                    owner_actor, decision_comment_key, decision_comment_url, decision_writers,
                    decided_at, todo_id, input_digest, pin_ref, pin_released_at,
                    disposition_state, notice_comment_id, notice_comment_url, delivery_commit,
                    delivery_comment_id, closed_at, updated_at
             FROM contribution_settlements
             WHERE todo_id = ?1 AND decision = 'adopt'",
            params![todo_id],
            |r| Ok(decode_settlement_row(&path, r)),
        )
        .optional()
        .map_err(&on_sql)?
        .transpose()
}

/// Records that the local Git custody pin for `todo_id` has been released after
/// durable placement confirmation.
pub(crate) fn mark_pin_released(
    home: &Home,
    todo_id: &str,
    now: Timestamp,
) -> Result<(), WorkError> {
    let path = home.state_db_file();
    let on_sql = StateDbError::sqlite(&path);
    let mut db = StateDb::open(home)?;
    let tx = db.transaction()?;
    tx.execute(
        "UPDATE contribution_settlements
         SET pin_released_at = ?2, updated_at = ?2
         WHERE todo_id = ?1 AND decision = 'adopt' AND pin_released_at IS NULL",
        params![todo_id, now.to_string()],
    )
    .map_err(&on_sql)?;
    tx.commit().map_err(&on_sql)?;
    Ok(())
}

/// Lock-free read of the settlement row for one `(project, repository, pull_request)`.
pub(crate) fn load_settlement_for_source(
    home: &Home,
    project: &ProjectSlug,
    repository: &str,
    pull_request: u64,
) -> Result<Option<ContributionSettlementRecord>, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(None);
    };
    let path = home.state_db_file();
    let on_sql = StateDbError::sqlite(&path);
    let pull_i64 = i64::try_from(pull_request)
        .map_err(|_| invalid(&path, format!("pull_request out of range: {pull_request}")))?;
    db.conn()
        .query_row(
            "SELECT project, repository, pull_request, decision, offer_id, comparison_digest,
                    head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
                    owner_actor, decision_comment_key, decision_comment_url, decision_writers,
                    decided_at, todo_id, input_digest, pin_ref, pin_released_at,
                    disposition_state, notice_comment_id, notice_comment_url, delivery_commit,
                    delivery_comment_id, closed_at, updated_at
             FROM contribution_settlements
             WHERE project = ?1 AND repository = ?2 AND pull_request = ?3",
            params![project.as_str(), repository, pull_i64],
            |r| Ok(decode_settlement_row(&path, r)),
        )
        .optional()
        .map_err(&on_sql)?
        .transpose()
}

/// Lock-free read of one source PR's action reader cursor.
pub(crate) fn load_action_cursor(
    home: &Home,
    project: &ProjectSlug,
    repository: &str,
    pull_request: u64,
) -> Result<Option<ActionCursor>, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(None);
    };
    let path = home.state_db_file();
    let on_sql = StateDbError::sqlite(&path);
    let pull_i64 = i64::try_from(pull_request)
        .map_err(|_| invalid(&path, format!("pull_request out of range: {pull_request}")))?;
    let row: Option<(String, String)> = db
        .conn()
        .query_row(
            "SELECT last_comment_key, last_comment_at
             FROM contribution_action_cursors
             WHERE project = ?1 AND repository = ?2 AND pull_request = ?3",
            params![project.as_str(), repository, pull_i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(&on_sql)?;
    Ok(row.map(|(last_comment_key, last_comment_at)| ActionCursor {
        last_comment_key,
        last_comment_at,
    }))
}

/// Persists updated action cursor and optional conditional ETag validator in
/// one short local writer transaction.
pub(crate) fn save_action_cursor_and_validator(
    home: &Home,
    project: &ProjectSlug,
    repository: &str,
    pull_request: u64,
    cursor: Option<&ActionCursor>,
    validator_key: &str,
    etag: Option<&str>,
) -> Result<(), WorkError> {
    if cursor.is_none() && etag.is_none() {
        return Ok(());
    }
    let path = home.state_db_file();
    let pull_i64 = i64::try_from(pull_request)
        .map_err(|_| invalid(&path, format!("pull_request out of range: {pull_request}")))?;
    let mut db = StateDb::open(home)?;
    let tx = db.transaction()?;
    let on_sql = StateDbError::sqlite(&path);
    if let Some(cursor) = cursor {
        tx.execute(
            "INSERT INTO contribution_action_cursors (
                 project, repository, pull_request, last_comment_key, last_comment_at
             ) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (project, repository, pull_request) DO UPDATE SET
                 last_comment_key = excluded.last_comment_key,
                 last_comment_at = excluded.last_comment_at",
            params![
                project.as_str(),
                repository,
                pull_i64,
                cursor.last_comment_key,
                cursor.last_comment_at,
            ],
        )
        .map_err(&on_sql)?;
    }
    if let Some(etag) = etag {
        RequestValidators::put_etag_in_tx(&tx, project, validator_key, etag)
            .map_err(map_runner_state_error)?;
    }
    tx.commit().map_err(&on_sql)?;
    Ok(())
}

/// Lock-free read of a cached conditional ETag validator for one source PR's
/// action comment stream.
pub(crate) fn load_action_validator(
    home: &Home,
    project: &ProjectSlug,
    validator_key: &str,
) -> Result<Option<String>, WorkError> {
    let validators = RequestValidators::new(RunnerState::new(home));
    validators
        .get_etag(project, validator_key)
        .map_err(map_runner_state_error)
}

fn decode_settlement_row(
    path: &Path,
    r: &instrukt_core::state_db::rusqlite::Row<'_>,
) -> Result<ContributionSettlementRecord, WorkError> {
    let on_sql = StateDbError::sqlite(path);
    let project_raw: String = r.get(0).map_err(&on_sql)?;
    let repository: String = r.get(1).map_err(&on_sql)?;
    let pull_raw: i64 = r.get(2).map_err(&on_sql)?;
    let decision_raw: String = r.get(3).map_err(&on_sql)?;
    let offer_id: String = r.get(4).map_err(&on_sql)?;
    let comparison_digest: String = r.get(5).map_err(&on_sql)?;
    let head_raw: String = r.get(6).map_err(&on_sql)?;
    let base_raw: String = r.get(7).map_err(&on_sql)?;
    let target_branch: String = r.get(8).map_err(&on_sql)?;
    let source_url: String = r.get(9).map_err(&on_sql)?;
    let contributor_login: String = r.get(10).map_err(&on_sql)?;
    let owner_actor: String = r.get(11).map_err(&on_sql)?;
    let decision_comment_key: String = r.get(12).map_err(&on_sql)?;
    let decision_comment_url: Option<String> = r.get(13).map_err(&on_sql)?;
    let writers_json: String = r.get(14).map_err(&on_sql)?;
    let decided_at_raw: String = r.get(15).map_err(&on_sql)?;
    let todo_id: Option<String> = r.get(16).map_err(&on_sql)?;
    let input_digest: Option<String> = r.get(17).map_err(&on_sql)?;
    let pin_ref: Option<String> = r.get(18).map_err(&on_sql)?;
    let pin_released_raw: Option<String> = r.get(19).map_err(&on_sql)?;
    let disposition_raw: String = r.get(20).map_err(&on_sql)?;
    let notice_comment_raw: Option<i64> = r.get(21).map_err(&on_sql)?;
    let notice_comment_url: Option<String> = r.get(22).map_err(&on_sql)?;
    let delivery_commit_raw: Option<String> = r.get(23).map_err(&on_sql)?;
    let delivery_comment_raw: Option<i64> = r.get(24).map_err(&on_sql)?;
    let closed_raw: Option<String> = r.get(25).map_err(&on_sql)?;
    let updated_raw: String = r.get(26).map_err(&on_sql)?;

    Ok(ContributionSettlementRecord {
        project: ProjectSlug::parse(&project_raw).map_err(|e| invalid(path, e.to_string()))?,
        repository,
        pull_request: u64::try_from(pull_raw)
            .map_err(|_| invalid(path, format!("invalid pull_request `{pull_raw}`")))?,
        decision: SettlementDecision::parse(&decision_raw)
            .ok_or_else(|| invalid(path, format!("invalid decision `{decision_raw}`")))?,
        offer_id,
        comparison_digest,
        head_sha: CommitSha::parse(&head_raw).map_err(|e| invalid(path, e.to_string()))?,
        comparison_base_sha: CommitSha::parse(&base_raw)
            .map_err(|e| invalid(path, e.to_string()))?,
        target_branch,
        source_url,
        contributor_login,
        owner_actor,
        decision_comment_key,
        decision_comment_url,
        decision_writers: serde_json::from_str(&writers_json)
            .map_err(|e| invalid(path, e.to_string()))?,
        decided_at: decided_at_raw
            .parse()
            .map_err(|e: jiff::Error| invalid(path, e.to_string()))?,
        todo_id,
        input_digest,
        pin_ref,
        pin_released_at: pin_released_raw
            .as_deref()
            .map(|s| {
                s.parse()
                    .map_err(|e: jiff::Error| invalid(path, e.to_string()))
            })
            .transpose()?,
        disposition_state: DispositionState::parse(&disposition_raw)
            .ok_or_else(|| invalid(path, format!("invalid disposition `{disposition_raw}`")))?,
        notice_comment_id: notice_comment_raw
            .map(|v| u64::try_from(v).map_err(|_| invalid(path, format!("invalid id `{v}`"))))
            .transpose()?,
        notice_comment_url,
        delivery_commit: delivery_commit_raw
            .as_deref()
            .map(|s| CommitSha::parse(s).map_err(|e| invalid(path, e.to_string())))
            .transpose()?,
        delivery_comment_id: delivery_comment_raw
            .map(|v| u64::try_from(v).map_err(|_| invalid(path, format!("invalid id `{v}`"))))
            .transpose()?,
        closed_at: closed_raw
            .as_deref()
            .map(|s| {
                s.parse()
                    .map_err(|e: jiff::Error| invalid(path, e.to_string()))
            })
            .transpose()?,
        updated_at: updated_raw
            .parse()
            .map_err(|e: jiff::Error| invalid(path, e.to_string()))?,
    })
}
