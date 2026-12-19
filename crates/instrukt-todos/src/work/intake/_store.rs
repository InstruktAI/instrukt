//! Compact Work-owned persistence for contributor pull-request intake in
//! `state/instrukt.db` (`outside_pull_requests`, schema v66).

use std::collections::BTreeSet;

use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, TodoSlug};
use instrukt_core::state_db::rusqlite::{self, OptionalExtension, params};
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::_mechanical::Stage1Status;
use crate::work::_error::WorkError;
use crate::work::_model::TodoId;

/// Owner recommendation returned by the Stage 3 capability-free model call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recommendation {
    Adopt,
    Decline,
}

impl Recommendation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Adopt => "adopt",
            Self::Decline => "decline",
        }
    }
}

/// Structured advisory output from Stage 3 capability-free assessment.
/// Stored privately and pruned once the owner decides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assessment {
    pub summary: String,
    pub problem_judgment: String,
    pub change_verification_judgment: String,
    pub doc_snippet_judgment: String,
    pub recommendation: Recommendation,
}

/// Recorded owner decision for an outside pull request head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    Adopted,
    Declined,
}

impl DecisionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Adopted => "adopted",
            Self::Declined => "declined",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "adopted" => Some(Self::Adopted),
            "declined" => Some(Self::Declined),
            _ => None,
        }
    }
}

/// Authoritative record for one `(project, pr_number, head_sha)` outside PR head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsidePrRecord {
    pub project: ProjectSlug,
    pub pr_number: u64,
    pub head_sha: CommitSha,
    pub proposal_digest: String,
    pub base_sha: String,
    pub pr_title: String,
    pub pr_author: String,
    pub pr_url: String,
    pub stage1_status: Stage1Status,
    pub stage1_findings: Vec<String>,
    pub status_published_digest: Option<String>,
    pub findings_comment_id: Option<u64>,
    pub screening_flagged: Option<bool>,
    pub assessment: Option<Assessment>,
    pub assessed_at: Option<String>,
    pub notified_at: Option<String>,
    pub decision: Option<DecisionKind>,
    pub decision_actor: Option<String>,
    pub decision_source: Option<String>,
    pub decided_at: Option<String>,
    pub adopted_todo_id: Option<TodoId>,
    pub adopted_todo_slug: Option<TodoSlug>,
    pub adopted_base_sha: Option<CommitSha>,
    pub adoption_comment_posted: bool,
    pub delivery_closed_at: Option<String>,
    pub updated_at: String,
}

/// Compact placement facts for a todo adopted from an outside pull request:
/// - `head_sha`: exact decided contributor commit (initial worktree tip)
/// - `review_base_sha`: canonical merge base preceding the contribution
///   (independent review & `commit_writers` range base)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptedSource {
    pub pr_number: u64,
    pub head_sha: CommitSha,
    pub review_base_sha: CommitSha,
    pub pr_url: String,
    pub adoption_comment_posted: bool,
    pub delivery_closed_at: Option<String>,
}

/// Store handle over `state/instrukt.db` for `outside_pull_requests`.
pub struct IntakeStore<'a> {
    home: &'a Home,
}

/// Borrowed payload for inserting or updating Stage 1 evaluation state.
pub struct Stage1Upsert<'a> {
    pub project: &'a ProjectSlug,
    pub pr_number: u64,
    pub head_sha: &'a CommitSha,
    pub proposal_digest: &'a str,
    pub base_sha: &'a str,
    pub pr_title: &'a str,
    pub pr_author: &'a str,
    pub pr_url: &'a str,
    pub status: Stage1Status,
    pub findings: &'a [String],
    pub now: Timestamp,
}

/// Borrowed payload for persisting Stage 2/3 screening and assessment output.
pub struct AssessmentUpdate<'a> {
    pub project: &'a ProjectSlug,
    pub pr_number: u64,
    pub head_sha: &'a CommitSha,
    pub proposal_digest: &'a str,
    pub screening_flagged: bool,
    pub assessment: &'a Assessment,
    pub now: Timestamp,
}

/// Borrowed payload for recording atomic explicit owner adoption.
pub struct AdoptionCommit<'a> {
    pub project: &'a ProjectSlug,
    pub pr_number: u64,
    pub head_sha: &'a CommitSha,
    pub actor: &'a str,
    pub source: &'a str,
    pub todo_id: &'a TodoId,
    pub todo_slug: &'a TodoSlug,
    pub adopted_base_sha: &'a CommitSha,
    pub now: Timestamp,
}

impl<'a> IntakeStore<'a> {
    pub fn new(home: &'a Home) -> Self {
        Self { home }
    }

    fn write_tx<T>(
        &self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<T>,
    ) -> Result<T, WorkError> {
        let mut db = StateDb::open(self.home)?;
        let path = db.path().to_path_buf();
        let tx = db.transaction()?;
        let value = f(&tx).map_err(StateDbError::sqlite(&path))?;
        tx.commit().map_err(StateDbError::sqlite(&path))?;
        Ok(value)
    }

    /// All PR numbers permanently excluded from intake for `project` because
    /// they were adopted into a todo.
    pub fn adopted_pulls(&self, project: &ProjectSlug) -> Result<BTreeSet<u64>, WorkError> {
        let Some(db) = StateRead::open(self.home)? else {
            return Ok(BTreeSet::new());
        };
        let mut stmt = db
            .conn()
            .prepare(
                "SELECT pr_number FROM outside_pull_requests
                 WHERE project = ?1 AND decision = 'adopted'",
            )
            .map_err(StateDbError::sqlite(db.path()))?;
        let rows = stmt
            .query_map([project.as_str()], |row| row.get::<_, i64>(0))
            .map_err(StateDbError::sqlite(db.path()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StateDbError::sqlite(db.path()))?;
        Ok(rows
            .into_iter()
            .filter_map(|n| u64::try_from(n).ok())
            .collect())
    }

    /// Returns true when `pr_number` has already been adopted for `project`.
    pub fn is_pr_adopted(&self, project: &ProjectSlug, pr_number: u64) -> Result<bool, WorkError> {
        let Some(db) = StateRead::open(self.home)? else {
            return Ok(false);
        };
        let found: Option<i64> = db
            .conn()
            .query_row(
                "SELECT 1 FROM outside_pull_requests
                 WHERE project = ?1 AND pr_number = ?2 AND decision = 'adopted'
                 LIMIT 1",
                params![project.as_str(), pr_number as i64],
                |row| row.get(0),
            )
            .optional()
            .map_err(StateDbError::sqlite(db.path()))?;
        Ok(found.is_some())
    }

    /// Loads one exact `(project, pr_number, head_sha)` record if present.
    pub fn get(
        &self,
        project: &ProjectSlug,
        pr_number: u64,
        head_sha: &CommitSha,
    ) -> Result<Option<OutsidePrRecord>, WorkError> {
        let Some(db) = StateRead::open(self.home)? else {
            return Ok(None);
        };
        let row = db
            .conn()
            .query_row(
                SELECT_COLUMNS_SQL_WHERE_PK,
                params![project.as_str(), pr_number as i64, head_sha.as_str()],
                row_to_record,
            )
            .optional()
            .map_err(StateDbError::sqlite(db.path()))?;
        Ok(row)
    }

    /// Loads the most recently updated record for `(project, pr_number)`.
    pub fn latest_for_pr(
        &self,
        project: &ProjectSlug,
        pr_number: u64,
    ) -> Result<Option<OutsidePrRecord>, WorkError> {
        let Some(db) = StateRead::open(self.home)? else {
            return Ok(None);
        };
        let row = db
            .conn()
            .query_row(
                SELECT_COLUMNS_SQL_LATEST_PR,
                params![project.as_str(), pr_number as i64],
                row_to_record,
            )
            .optional()
            .map_err(StateDbError::sqlite(db.path()))?;
        Ok(row)
    }

    /// Lists all tracked outside PR records for `project`, ordered by PR number.
    pub fn list(&self, project: &ProjectSlug) -> Result<Vec<OutsidePrRecord>, WorkError> {
        let Some(db) = StateRead::open(self.home)? else {
            return Ok(Vec::new());
        };
        let mut stmt = db
            .conn()
            .prepare(SELECT_COLUMNS_SQL_PROJECT)
            .map_err(StateDbError::sqlite(db.path()))?;
        let rows = stmt
            .query_map([project.as_str()], row_to_record)
            .map_err(StateDbError::sqlite(db.path()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(StateDbError::sqlite(db.path()))?;
        Ok(rows)
    }

    /// Returns whether any currently open outside PR owes GitHub status/comment
    /// publication or Stage 2/3 assessment work for `project`, or an adopted PR
    /// owes its continuation comment retry. Superseded/closed heads and
    /// un-notified local rows never keep GitHub work owed.
    pub fn has_owed_work(
        &self,
        project: &ProjectSlug,
        outside_pulls: &[(u64, CommitSha)],
    ) -> Result<bool, WorkError> {
        let Some(db) = StateRead::open(self.home)? else {
            return Ok(!outside_pulls.is_empty());
        };
        let pending_adoption_comments: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(1) FROM outside_pull_requests
                 WHERE project = ?1 AND decision = 'adopted' AND adoption_comment_posted = 0",
                [project.as_str()],
                |row| row.get(0),
            )
            .map_err(StateDbError::sqlite(db.path()))?;
        if pending_adoption_comments > 0 {
            return Ok(true);
        }
        for (pr_number, head_sha) in outside_pulls {
            let adopted: Option<i64> = db
                .conn()
                .query_row(
                    "SELECT 1 FROM outside_pull_requests
                     WHERE project = ?1 AND pr_number = ?2 AND decision = 'adopted'
                     LIMIT 1",
                    params![project.as_str(), *pr_number as i64],
                    |row| row.get(0),
                )
                .optional()
                .map_err(StateDbError::sqlite(db.path()))?;
            if adopted.is_some() {
                continue;
            }
            struct OwedRow {
                digest: String,
                published_digest: Option<String>,
                stage1_status: String,
                assessment_json: Option<String>,
                decision: Option<String>,
            }
            let row = db
                .conn()
                .query_row(
                    "SELECT proposal_digest, status_published_digest, stage1_status,
                            assessment_json, decision
                     FROM outside_pull_requests
                     WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3",
                    params![project.as_str(), *pr_number as i64, head_sha.as_str()],
                    |r| {
                        Ok(OwedRow {
                            digest: r.get(0)?,
                            published_digest: r.get(1)?,
                            stage1_status: r.get(2)?,
                            assessment_json: r.get(3)?,
                            decision: r.get(4)?,
                        })
                    },
                )
                .optional()
                .map_err(StateDbError::sqlite(db.path()))?;
            match row {
                None => return Ok(true),
                Some(OwedRow {
                    decision: Some(_), ..
                }) => continue,
                Some(OwedRow {
                    digest,
                    published_digest,
                    stage1_status,
                    assessment_json,
                    decision: None,
                }) => {
                    if published_digest.as_deref() != Some(digest.as_str())
                        || (stage1_status == "passed" && assessment_json.is_none())
                    {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// Looks up the adopted outside PR source linked to `todo_id`, if any.
    pub fn adopted_source_for_todo(
        &self,
        project: &ProjectSlug,
        todo_id: &TodoId,
    ) -> Result<Option<AdoptedSource>, WorkError> {
        let Some(db) = StateRead::open(self.home)? else {
            return Ok(None);
        };
        let row = db
            .conn()
            .query_row(
                "SELECT pr_number, head_sha, adopted_base_sha, pr_url,
                        adoption_comment_posted, delivery_closed_at
                 FROM outside_pull_requests
                 WHERE project = ?1 AND adopted_todo_id = ?2 AND decision = 'adopted'
                 LIMIT 1",
                params![project.as_str(), todo_id.as_str()],
                |row| {
                    let pr_number = row.get::<_, i64>(0)? as u64;
                    let head_raw: String = row.get(1)?;
                    let base_raw: Option<String> = row.get(2)?;
                    let pr_url: String = row.get(3)?;
                    let adoption_comment_posted = row.get::<_, i64>(4)? != 0;
                    let delivery_closed_at: Option<String> = row.get(5)?;
                    Ok((
                        pr_number,
                        head_raw,
                        base_raw,
                        pr_url,
                        adoption_comment_posted,
                        delivery_closed_at,
                    ))
                },
            )
            .optional()
            .map_err(StateDbError::sqlite(db.path()))?;
        let Some((
            pr_number,
            head_raw,
            base_raw,
            pr_url,
            adoption_comment_posted,
            delivery_closed_at,
        )) = row
        else {
            return Ok(None);
        };
        let head_sha = CommitSha::parse(&head_raw).map_err(|e| {
            WorkError::refused(format!("invalid stored adopted head sha `{head_raw}`: {e}"))
        })?;
        let review_base_sha = base_raw
            .as_deref()
            .and_then(|s| CommitSha::parse(s).ok())
            .unwrap_or_else(|| head_sha.clone());
        Ok(Some(AdoptedSource {
            pr_number,
            head_sha,
            review_base_sha,
            pr_url,
            adoption_comment_posted,
            delivery_closed_at,
        }))
    }

    /// Inserts or updates Stage 1 evaluation for `(project, pr_number, head_sha)`.
    /// When `proposal_digest` changed on an undecided head (e.g. PR description
    /// edited), resets Stage 2/3 screening, assessment, and notification fields
    /// so the updated proposal is evaluated fresh.
    pub fn upsert_stage1(&self, input: Stage1Upsert<'_>) -> Result<OutsidePrRecord, WorkError> {
        let Stage1Upsert {
            project,
            pr_number,
            head_sha,
            proposal_digest,
            base_sha,
            pr_title,
            pr_author,
            pr_url,
            status,
            findings,
            now,
        } = input;
        let findings_json = serde_json::to_string(findings)
            .map_err(|e| WorkError::refused(format!("encode stage1 findings: {e}")))?;
        let now_str = now.to_string();
        self.write_tx(|tx| {
            let existing: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT proposal_digest, decision FROM outside_pull_requests
                     WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3",
                    params![project.as_str(), pr_number as i64, head_sha.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            match existing {
                Some((_, Some(_))) => {
                    // Already decided: never mutate decided heads.
                }
                Some((old_digest, None)) if old_digest == proposal_digest => {
                    tx.execute(
                        "UPDATE outside_pull_requests
                         SET pr_title = ?4, pr_author = ?5, pr_url = ?6,
                             stage1_status = ?7, stage1_findings_json = ?8, updated_at = ?9
                         WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3",
                        params![
                            project.as_str(),
                            pr_number as i64,
                            head_sha.as_str(),
                            pr_title,
                            pr_author,
                            pr_url,
                            status.as_str(),
                            findings_json,
                            now_str,
                        ],
                    )?;
                }
                Some(_) => {
                    // Proposal digest changed (body/title edited): reset downstream stages.
                    tx.execute(
                        "UPDATE outside_pull_requests
                         SET proposal_digest = ?4, base_sha = ?5, pr_title = ?6,
                             pr_author = ?7, pr_url = ?8, stage1_status = ?9,
                             stage1_findings_json = ?10, status_published_digest = NULL,
                             screening_flagged = NULL, assessment_json = NULL,
                             assessed_at = NULL, notified_at = NULL, updated_at = ?11
                         WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3",
                        params![
                            project.as_str(),
                            pr_number as i64,
                            head_sha.as_str(),
                            proposal_digest,
                            base_sha,
                            pr_title,
                            pr_author,
                            pr_url,
                            status.as_str(),
                            findings_json,
                            now_str,
                        ],
                    )?;
                }
                None => {
                    // A newer head arrived for this PR: prune stale private
                    // assessment prose from any earlier undecided heads.
                    tx.execute(
                        "UPDATE outside_pull_requests
                         SET assessment_json = NULL, updated_at = ?4
                         WHERE project = ?1 AND pr_number = ?2 AND head_sha != ?3
                           AND decision IS NULL AND assessment_json IS NOT NULL",
                        params![
                            project.as_str(),
                            pr_number as i64,
                            head_sha.as_str(),
                            now_str
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO outside_pull_requests (
                             project, pr_number, head_sha, proposal_digest, base_sha,
                             pr_title, pr_author, pr_url, stage1_status, stage1_findings_json,
                             updated_at
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                        params![
                            project.as_str(),
                            pr_number as i64,
                            head_sha.as_str(),
                            proposal_digest,
                            base_sha,
                            pr_title,
                            pr_author,
                            pr_url,
                            status.as_str(),
                            findings_json,
                            now_str,
                        ],
                    )?;
                }
            }
            Ok(())
        })?;
        self.get(project, pr_number, head_sha)?
            .ok_or_else(|| WorkError::refused("outside pull request record disappeared"))
    }

    /// Records that the `instrukt/contributor-bar` status (and optional findings
    /// comment ID) was published for `proposal_digest`.
    pub fn mark_status_published(
        &self,
        project: &ProjectSlug,
        pr_number: u64,
        head_sha: &CommitSha,
        proposal_digest: &str,
        findings_comment_id: Option<u64>,
        now: Timestamp,
    ) -> Result<(), WorkError> {
        let now_str = now.to_string();
        self.write_tx(|tx| {
            tx.execute(
                "UPDATE outside_pull_requests
                 SET status_published_digest = ?4,
                     findings_comment_id = COALESCE(?5, findings_comment_id),
                     updated_at = ?6
                 WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3",
                params![
                    project.as_str(),
                    pr_number as i64,
                    head_sha.as_str(),
                    proposal_digest,
                    findings_comment_id.map(|id| id as i64),
                    now_str,
                ],
            )?;
            Ok(())
        })
    }

    /// Persists Stage 2 screening flag and Stage 3 private advisory assessment.
    pub fn save_assessment(&self, input: AssessmentUpdate<'_>) -> Result<(), WorkError> {
        let AssessmentUpdate {
            project,
            pr_number,
            head_sha,
            proposal_digest,
            screening_flagged,
            assessment,
            now,
        } = input;
        let json = serde_json::to_string(assessment)
            .map_err(|e| WorkError::refused(format!("encode assessment: {e}")))?;
        let now_str = now.to_string();
        self.write_tx(|tx| {
            tx.execute(
                "UPDATE outside_pull_requests
                 SET screening_flagged = ?5, assessment_json = ?6,
                     assessed_at = ?7, updated_at = ?7
                 WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3
                   AND proposal_digest = ?4 AND decision IS NULL",
                params![
                    project.as_str(),
                    pr_number as i64,
                    head_sha.as_str(),
                    proposal_digest,
                    i64::from(screening_flagged),
                    json,
                    now_str,
                ],
            )?;
            Ok(())
        })
    }

    /// Marks that private owner escalation has been delivered for this head.
    pub fn mark_notified(
        &self,
        project: &ProjectSlug,
        pr_number: u64,
        head_sha: &CommitSha,
        now: Timestamp,
    ) -> Result<(), WorkError> {
        let now_str = now.to_string();
        self.write_tx(|tx| {
            tx.execute(
                "UPDATE outside_pull_requests
                 SET notified_at = ?4, updated_at = ?4
                 WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3",
                params![
                    project.as_str(),
                    pr_number as i64,
                    head_sha.as_str(),
                    now_str
                ],
            )?;
            Ok(())
        })
    }

    /// Records explicit owner adoption atomically and prunes private assessment
    /// prose. Enforces the partial unique index (at most one adoption per PR).
    pub fn record_adoption(&self, input: AdoptionCommit<'_>) -> Result<(), WorkError> {
        let AdoptionCommit {
            project,
            pr_number,
            head_sha,
            actor,
            source,
            todo_id,
            todo_slug,
            adopted_base_sha,
            now,
        } = input;
        let now_str = now.to_string();
        self.write_tx(|tx| {
            let changed = tx.execute(
                "UPDATE outside_pull_requests
                 SET decision = 'adopted',
                     decision_actor = ?4,
                     decision_source = ?5,
                     decided_at = ?6,
                     adopted_todo_id = ?7,
                     adopted_todo_slug = ?8,
                     adopted_base_sha = ?9,
                     assessment_json = NULL,
                     updated_at = ?6
                 WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3
                   AND decision IS NULL",
                params![
                    project.as_str(),
                    pr_number as i64,
                    head_sha.as_str(),
                    actor,
                    source,
                    now_str,
                    todo_id.as_str(),
                    todo_slug.as_str(),
                    adopted_base_sha.as_str(),
                ],
            )?;
            if changed == 0 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            // Prune stale private assessment prose from any earlier heads of
            // the same PR so superseded rows never appear pending.
            tx.execute(
                "UPDATE outside_pull_requests
                 SET assessment_json = NULL, updated_at = ?4
                 WHERE project = ?1 AND pr_number = ?2 AND head_sha != ?3
                   AND assessment_json IS NOT NULL",
                params![
                    project.as_str(),
                    pr_number as i64,
                    head_sha.as_str(),
                    now_str
                ],
            )?;
            Ok(())
        })
        .map_err(|err| {
            WorkError::refused(format!(
                "cannot adopt PR #{pr_number} at `{head_sha}`: already decided or absent ({err})"
            ))
        })
    }

    /// Records explicit owner decline and prunes private assessment prose.
    pub fn record_decline(
        &self,
        project: &ProjectSlug,
        pr_number: u64,
        head_sha: &CommitSha,
        actor: &str,
        source: &str,
        now: Timestamp,
    ) -> Result<(), WorkError> {
        let now_str = now.to_string();
        self.write_tx(|tx| {
            let changed = tx.execute(
                "UPDATE outside_pull_requests
                 SET decision = 'declined',
                     decision_actor = ?4,
                     decision_source = ?5,
                     decided_at = ?6,
                     assessment_json = NULL,
                     updated_at = ?6
                 WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3
                   AND decision IS NULL",
                params![
                    project.as_str(),
                    pr_number as i64,
                    head_sha.as_str(),
                    actor,
                    source,
                    now_str,
                ],
            )?;
            if changed == 0 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            // Prune stale private assessment prose from any earlier heads of
            // the same PR so superseded rows never appear pending.
            tx.execute(
                "UPDATE outside_pull_requests
                 SET assessment_json = NULL, updated_at = ?4
                 WHERE project = ?1 AND pr_number = ?2 AND head_sha != ?3
                   AND assessment_json IS NOT NULL",
                params![
                    project.as_str(),
                    pr_number as i64,
                    head_sha.as_str(),
                    now_str
                ],
            )?;
            Ok(())
        })
        .map_err(|err| {
            WorkError::refused(format!(
                "cannot decline PR #{pr_number} at `{head_sha}`: already decided or absent ({err})"
            ))
        })
    }

    /// Marks that the adoption continuation comment was posted on the outside PR.
    pub fn mark_adoption_comment_posted(
        &self,
        project: &ProjectSlug,
        pr_number: u64,
        head_sha: &CommitSha,
        now: Timestamp,
    ) -> Result<(), WorkError> {
        let now_str = now.to_string();
        self.write_tx(|tx| {
            tx.execute(
                "UPDATE outside_pull_requests
                 SET adoption_comment_posted = 1, updated_at = ?4
                 WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3",
                params![
                    project.as_str(),
                    pr_number as i64,
                    head_sha.as_str(),
                    now_str
                ],
            )?;
            Ok(())
        })
    }

    /// Marks that the source outside PR was closed upon todo delivery.
    pub fn mark_delivery_closed(
        &self,
        project: &ProjectSlug,
        todo_id: &TodoId,
        now: Timestamp,
    ) -> Result<(), WorkError> {
        let now_str = now.to_string();
        self.write_tx(|tx| {
            tx.execute(
                "UPDATE outside_pull_requests
                 SET delivery_closed_at = ?3, updated_at = ?3
                 WHERE project = ?1 AND adopted_todo_id = ?2 AND decision = 'adopted'",
                params![project.as_str(), todo_id.as_str(), now_str],
            )?;
            Ok(())
        })
    }
}

const SELECT_COLUMNS_SQL_WHERE_PK: &str = "SELECT
    project, pr_number, head_sha, proposal_digest, base_sha,
    pr_title, pr_author, pr_url, stage1_status, stage1_findings_json,
    status_published_digest, findings_comment_id, screening_flagged,
    assessment_json, assessed_at, notified_at, decision, decision_actor, decision_source,
    decided_at, adopted_todo_id, adopted_todo_slug, adopted_base_sha,
    adoption_comment_posted, delivery_closed_at, updated_at
FROM outside_pull_requests
WHERE project = ?1 AND pr_number = ?2 AND head_sha = ?3";

const SELECT_COLUMNS_SQL_LATEST_PR: &str = "SELECT
    project, pr_number, head_sha, proposal_digest, base_sha,
    pr_title, pr_author, pr_url, stage1_status, stage1_findings_json,
    status_published_digest, findings_comment_id, screening_flagged,
    assessment_json, assessed_at, notified_at, decision, decision_actor, decision_source,
    decided_at, adopted_todo_id, adopted_todo_slug, adopted_base_sha,
    adoption_comment_posted, delivery_closed_at, updated_at
FROM outside_pull_requests
WHERE project = ?1 AND pr_number = ?2
ORDER BY updated_at DESC
LIMIT 1";

const SELECT_COLUMNS_SQL_PROJECT: &str = "SELECT
    project, pr_number, head_sha, proposal_digest, base_sha,
    pr_title, pr_author, pr_url, stage1_status, stage1_findings_json,
    status_published_digest, findings_comment_id, screening_flagged,
    assessment_json, assessed_at, notified_at, decision, decision_actor, decision_source,
    decided_at, adopted_todo_id, adopted_todo_slug, adopted_base_sha,
    adoption_comment_posted, delivery_closed_at, updated_at
FROM outside_pull_requests
WHERE project = ?1
ORDER BY pr_number ASC, updated_at DESC";

fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<OutsidePrRecord> {
    let project_raw: String = row.get(0)?;
    let pr_number = row.get::<_, i64>(1)? as u64;
    let head_raw: String = row.get(2)?;
    let stage1_raw: String = row.get(8)?;
    let findings_raw: String = row.get(9)?;
    let assessment_raw: Option<String> = row.get(13)?;
    let decision_raw: Option<String> = row.get(16)?;
    let todo_id_raw: Option<String> = row.get(20)?;
    let todo_slug_raw: Option<String> = row.get(21)?;
    let base_sha_raw: Option<String> = row.get(22)?;

    let project = ProjectSlug::parse(&project_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let head_sha = CommitSha::parse(&head_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let stage1_status = Stage1Status::parse(&stage1_raw).unwrap_or(Stage1Status::Failed);
    let stage1_findings: Vec<String> = serde_json::from_str(&findings_raw).unwrap_or_default();
    let assessment: Option<Assessment> = assessment_raw
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok());
    let decision = decision_raw.as_deref().and_then(DecisionKind::parse);
    let adopted_todo_id = todo_id_raw.as_deref().and_then(TodoId::parse);
    let adopted_todo_slug = todo_slug_raw
        .as_deref()
        .and_then(|raw| TodoSlug::parse(raw).ok());
    let adopted_base_sha = base_sha_raw
        .as_deref()
        .and_then(|raw| CommitSha::parse(raw).ok());

    Ok(OutsidePrRecord {
        project,
        pr_number,
        head_sha,
        proposal_digest: row.get(3)?,
        base_sha: row.get(4)?,
        pr_title: row.get(5)?,
        pr_author: row.get(6)?,
        pr_url: row.get(7)?,
        stage1_status,
        stage1_findings,
        status_published_digest: row.get(10)?,
        findings_comment_id: row.get::<_, Option<i64>>(11)?.map(|v| v as u64),
        screening_flagged: row.get::<_, Option<i64>>(12)?.map(|v| v != 0),
        assessment,
        assessed_at: row.get(14)?,
        notified_at: row.get(15)?,
        decision,
        decision_actor: row.get(17)?,
        decision_source: row.get(18)?,
        decided_at: row.get(19)?,
        adopted_todo_id,
        adopted_todo_slug,
        adopted_base_sha,
        adoption_comment_posted: row.get::<_, i64>(23)? != 0,
        delivery_closed_at: row.get(24)?,
        updated_at: row.get(25)?,
    })
}
