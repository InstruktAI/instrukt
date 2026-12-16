//! Durable record of what instrukt last wrote to each GitHub review verdict
//! destination (`state-database`, `review_publications`; `github-apps`,
//! Verdict publication).
//!
//! Written strictly AFTER GitHub accepts a status or pull-request review write
//! (or after a conditional read confirms the destination already matches),
//! under a short `state/writer.lock` transaction — never pre-effect and never
//! across network I/O (`sdlc/policy/state-storage`). Readers take no lock.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::state_db::rusqlite::params;
use instrukt_runner::events::GateHoldCause;
use instrukt_runner::interfaces::PublishTrigger;
use jiff::Timestamp;

use super::_publication::Published;
use super::_recognition::StatusTarget;
use super::{_store, Moment, ReviewError, Verdict};
use crate::evidence::ContentDigest;

/// Closed GitHub commit-status state vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommitStatusState {
    Pending,
    Success,
    Failure,
    Error,
}

impl CommitStatusState {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            CommitStatusState::Pending => "pending",
            CommitStatusState::Success => "success",
            CommitStatusState::Failure => "failure",
            CommitStatusState::Error => "error",
        }
    }

    pub(super) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(CommitStatusState::Pending),
            "success" => Some(CommitStatusState::Success),
            "failure" => Some(CommitStatusState::Failure),
            "error" => Some(CommitStatusState::Error),
            _ => None,
        }
    }
}

/// Closed source of a published commit status: either a commit verdict (head
/// verdict or derived approval) or a candidate gate hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StatusSource {
    Verdict(Published),
    GateHold(GateHoldCause),
}

/// Closed lookup key inside one project's `review_publications` table.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum PublicationKey {
    Status(CommitSha),
    PullReview {
        commit: CommitSha,
        pull_request: u64,
    },
}

impl PublicationKey {
    fn db_parts(&self) -> (&CommitSha, &'static str, u64) {
        match self {
            PublicationKey::Status(commit) => (commit, "status", 0),
            PublicationKey::PullReview {
                commit,
                pull_request,
            } => (commit, "pull_review", *pull_request),
        }
    }
}

/// Persisted record for one pull-request review destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PullReviewRecord {
    pub commit_id: CommitSha,
    pub pull_request: u64,
    pub published: Published,
    pub review_url: Option<String>,
    pub written_at: Timestamp,
}

impl PullReviewRecord {
    /// Whether this persisted pull-review row matches `published` on every
    /// contract field `(verdict, name, moment)`.
    pub(super) fn matches(&self, published: &Published) -> bool {
        self.published == *published
    }
}

/// Persisted record for one commit-status destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CommitStatusRecord {
    pub commit_id: CommitSha,
    pub source: StatusSource,
    pub state: CommitStatusState,
    pub description: String,
    pub review_url: Option<String>,
    pub written_at: Timestamp,
}

impl CommitStatusRecord {
    /// Whether this persisted status row matches `target`'s source, state, and
    /// description, and — when `wanted_review_url` is `Some` — its linked
    /// `review_url`.
    pub(super) fn matches(
        &self,
        target: &StatusTarget<'_>,
        wanted_review_url: Option<&str>,
    ) -> bool {
        if !self.matches_ignoring_link(target) {
            return false;
        }
        match wanted_review_url {
            Some(url) => self.review_url.as_deref() == Some(url),
            None => true,
        }
    }

    /// Whether this persisted status row matches `target`'s source, state, and
    /// description regardless of linked `review_url`.
    pub(super) fn matches_ignoring_link(&self, target: &StatusTarget<'_>) -> bool {
        let (desired_state, desired_desc) = target.desired_status();
        self.source == target.source()
            && self.state == desired_state
            && self.description == desired_desc
    }
}

/// Closed discriminated record for one `review_publications` row: each variant
/// carries only the fields valid for its destination kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PublicationRecord {
    PullReview(PullReviewRecord),
    CommitStatus(CommitStatusRecord),
}

impl PublicationRecord {
    pub(super) fn key(&self) -> PublicationKey {
        match self {
            PublicationRecord::PullReview(r) => PublicationKey::PullReview {
                commit: r.commit_id.clone(),
                pull_request: r.pull_request,
            },
            PublicationRecord::CommitStatus(r) => PublicationKey::Status(r.commit_id.clone()),
        }
    }

    pub(super) fn as_pull_review(&self) -> Option<&PullReviewRecord> {
        match self {
            PublicationRecord::PullReview(r) => Some(r),
            PublicationRecord::CommitStatus(_) => None,
        }
    }

    pub(super) fn as_commit_status(&self) -> Option<&CommitStatusRecord> {
        match self {
            PublicationRecord::CommitStatus(r) => Some(r),
            PublicationRecord::PullReview(_) => None,
        }
    }

    pub(super) fn log_fields(&self) -> (&CommitSha, &'static str, u64) {
        match self {
            PublicationRecord::PullReview(r) => (&r.commit_id, "pull_review", r.pull_request),
            PublicationRecord::CommitStatus(r) => (&r.commit_id, "status", 0),
        }
    }
}

/// Single-owner decision for whether a publication destination is up to date,
/// owed a direct write, or must be read conditionally before writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DestinationNeed {
    UpToDate,
    WriteDirectly,
    ReadFirst { local_matches: bool },
}

impl DestinationNeed {
    pub(super) fn is_owed(self) -> bool {
        self != Self::UpToDate
    }

    pub(super) fn read_first_local_matches(self) -> Option<bool> {
        match self {
            Self::ReadFirst { local_matches } => Some(local_matches),
            Self::UpToDate | Self::WriteDirectly => None,
        }
    }
}

fn commit_foreign(commit: &CommitSha, trigger: &PublishTrigger) -> bool {
    trigger.sweep || trigger.notice_commits.contains(commit)
}

/// Decides whether a pull-request review destination is up to date, owed a
/// direct write (recorded prior version differs and no foreign trigger fired),
/// or must be read conditionally first (no record — first write or invalidated
/// after an unknown outcome — or a foreign-change trigger fired).
pub(super) fn pull_review_need(
    recorded: Option<&PullReviewRecord>,
    published: &Published,
    commit: &CommitSha,
    pull_request: u64,
    trigger: &PublishTrigger,
) -> DestinationNeed {
    let foreign = commit_foreign(commit, trigger) || trigger.notice_pulls.contains(&pull_request);
    let already_matches = recorded.is_some_and(|row| row.matches(published));
    if already_matches && !foreign {
        DestinationNeed::UpToDate
    } else if recorded.is_none() || foreign {
        DestinationNeed::ReadFirst {
            local_matches: already_matches,
        }
    } else {
        DestinationNeed::WriteDirectly
    }
}

/// Decides whether a commit-status destination is up to date, owed a direct
/// write, or must be read conditionally first.
pub(super) fn commit_status_need(
    recorded: Option<&CommitStatusRecord>,
    target: &StatusTarget<'_>,
    wanted_link: Option<&str>,
    commit: &CommitSha,
    trigger: &PublishTrigger,
) -> DestinationNeed {
    let foreign = commit_foreign(commit, trigger);
    let already_matches = recorded.is_some_and(|row| row.matches(target, wanted_link));
    if already_matches && !foreign {
        DestinationNeed::UpToDate
    } else if recorded.is_none() || foreign {
        DestinationNeed::ReadFirst {
            local_matches: already_matches,
        }
    } else {
        DestinationNeed::WriteDirectly
    }
}

/// Single-owner decision for whether a commit status is locally confirmed to
/// show a verdict (ignoring linked `review_url`), unconfirmed on an idle round
/// where live reads are skipped, or requires a conditional live read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StatusPresence {
    ConfirmedLocally,
    UnconfirmedIdle,
    ReadLive,
}

/// Decides whether `recorded` already confirms `target`'s status (ignoring
/// linked `review_url`), leaves it unconfirmed on a non-foreign idle round, or
/// requires a live conditional read.
pub(super) fn commit_status_presence(
    recorded: Option<&CommitStatusRecord>,
    target: &StatusTarget<'_>,
    commit: &CommitSha,
    trigger: &PublishTrigger,
    read_if_unrecorded: bool,
) -> StatusPresence {
    if !commit_foreign(commit, trigger) {
        if recorded.is_some_and(|row| row.matches_ignoring_link(target)) {
            return StatusPresence::ConfirmedLocally;
        }
        if !read_if_unrecorded {
            return StatusPresence::UnconfirmedIdle;
        }
    }
    StatusPresence::ReadLive
}

/// Lock-free load of every `review_publications` row for `project`.
pub(super) fn load_project(
    home: &Home,
    project: &ProjectSlug,
) -> Result<BTreeMap<PublicationKey, PublicationRecord>, ReviewError> {
    let Some(conn) = _store::reader(home)? else {
        return Ok(BTreeMap::new());
    };
    let mut stmt = conn
        .prepare(
            "SELECT commit_id, destination_kind, pull_request, verdict, name, moment,
                    status_state, status_description, review_url, written_at
             FROM review_publications
             WHERE project = ?1",
        )
        .map_err(|e| ReviewError::Record(e.to_string()))?;
    let rows = stmt
        .query_map([project.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, String>(9)?,
            ))
        })
        .map_err(|e| ReviewError::Record(e.to_string()))?;
    let mut out = BTreeMap::new();
    for raw in rows {
        let (
            commit_str,
            kind_str,
            pr_raw,
            verdict_str,
            name_str,
            moment_str,
            status_state,
            status_description,
            review_url,
            written_str,
        ) = raw.map_err(|e| ReviewError::Record(e.to_string()))?;
        let Ok(commit_id) = CommitSha::parse(&commit_str) else {
            continue;
        };
        let Ok(pull_request) = u64::try_from(pr_raw) else {
            continue;
        };
        let Ok(written_at) = written_str.parse::<Timestamp>() else {
            continue;
        };
        match kind_str.as_str() {
            "pull_review" if pull_request > 0 => {
                let Some(verdict) = Verdict::parse(&verdict_str) else {
                    continue;
                };
                let Some(moment) = Moment::parse(&moment_str) else {
                    continue;
                };
                let record = PublicationRecord::PullReview(PullReviewRecord {
                    commit_id,
                    pull_request,
                    published: Published {
                        verdict,
                        name: ContentDigest::new(&name_str),
                        moment,
                    },
                    review_url,
                    written_at,
                });
                out.insert(record.key(), record);
            }
            "status" if pull_request == 0 => {
                let Some(state) = status_state.as_deref().and_then(CommitStatusState::parse) else {
                    continue;
                };
                let Some(description) = status_description else {
                    continue;
                };
                let source = if let Some(cause) = GateHoldCause::parse(&name_str) {
                    StatusSource::GateHold(cause)
                } else {
                    let Some(verdict) = Verdict::parse(&verdict_str) else {
                        continue;
                    };
                    let Some(moment) = Moment::parse(&moment_str) else {
                        continue;
                    };
                    StatusSource::Verdict(Published {
                        verdict,
                        name: ContentDigest::new(&name_str),
                        moment,
                    })
                };
                let record = PublicationRecord::CommitStatus(CommitStatusRecord {
                    commit_id,
                    source,
                    state,
                    description,
                    review_url,
                    written_at,
                });
                out.insert(record.key(), record);
            }
            _ => continue,
        }
    }
    Ok(out)
}

/// Persists `row` under a short `state/writer.lock` WAL transaction strictly
/// after GitHub has accepted or confirmed the destination.
pub(super) fn upsert(
    home: &Home,
    project: &ProjectSlug,
    row: &PublicationRecord,
) -> Result<(), ReviewError> {
    let (
        commit_id,
        kind,
        pull_request,
        verdict,
        name,
        moment,
        status_state,
        status_description,
        review_url,
        written_at,
    ) = match row {
        PublicationRecord::PullReview(r) => (
            r.commit_id.as_str(),
            "pull_review",
            r.pull_request,
            r.published.verdict.as_str(),
            r.published.name.as_str(),
            r.published.moment.to_string(),
            None,
            None,
            r.review_url.as_deref(),
            r.written_at.to_string(),
        ),
        PublicationRecord::CommitStatus(r) => {
            let (verdict, name, moment) = match &r.source {
                StatusSource::Verdict(p) => {
                    (p.verdict.as_str(), p.name.as_str(), p.moment.to_string())
                }
                StatusSource::GateHold(cause) => (
                    Verdict::NeedsWork.as_str(),
                    cause.as_str(),
                    r.written_at.to_string(),
                ),
            };
            (
                r.commit_id.as_str(),
                "status",
                0,
                verdict,
                name,
                moment,
                Some(r.state.as_str()),
                Some(r.description.as_str()),
                r.review_url.as_deref(),
                r.written_at.to_string(),
            )
        }
    };
    let pr_i64 = i64::try_from(pull_request).map_err(|_| {
        ReviewError::Record(format!("pull request number out of range: {pull_request}"))
    })?;
    let mut db = _store::open(home)?;
    db.write(|tx| {
        tx.execute(
            "INSERT INTO review_publications (
                project, commit_id, destination_kind, pull_request,
                verdict, name, moment, status_state, status_description, review_url, written_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT (project, commit_id, destination_kind, pull_request) DO UPDATE SET
                verdict = excluded.verdict,
                name = excluded.name,
                moment = excluded.moment,
                status_state = excluded.status_state,
                status_description = excluded.status_description,
                review_url = excluded.review_url,
                written_at = excluded.written_at",
            params![
                project.as_str(),
                commit_id,
                kind,
                pr_i64,
                verdict,
                name,
                moment,
                status_state,
                status_description,
                review_url,
                written_at,
            ],
        )
        .map_err(|e| ReviewError::Record(e.to_string()))?;
        Ok(())
    })
}

/// Removes one destination's persisted row when a write fails with an unknown
/// outcome so the next round reads GitHub conditionally before writing again.
pub(super) fn delete_destination(
    home: &Home,
    project: &ProjectSlug,
    key: &PublicationKey,
) -> Result<(), ReviewError> {
    let (commit_id, kind, pull_request) = key.db_parts();
    let pr_i64 = i64::try_from(pull_request).map_err(|_| {
        ReviewError::Record(format!("pull request number out of range: {pull_request}"))
    })?;
    let mut db = _store::open(home)?;
    db.write(|tx| {
        tx.execute(
            "DELETE FROM review_publications
             WHERE project = ?1 AND commit_id = ?2 AND destination_kind = ?3 AND pull_request = ?4",
            params![project.as_str(), commit_id.as_str(), kind, pr_i64],
        )
        .map_err(|e| ReviewError::Record(e.to_string()))?;
        Ok(())
    })
}

/// Prunes rows for commits/pulls no longer active, skipping the writer lock
/// completely when nothing needs pruning.
pub(super) fn prune(
    home: &Home,
    project: &ProjectSlug,
    keep_commits: &BTreeSet<CommitSha>,
    keep_pulls: &BTreeSet<u64>,
) -> Result<(), ReviewError> {
    let existing = load_project(home, project)?;
    let stale: Vec<PublicationKey> = existing
        .keys()
        .filter(|key| match key {
            PublicationKey::Status(commit) => !keep_commits.contains(commit),
            PublicationKey::PullReview {
                commit,
                pull_request,
            } => !keep_commits.contains(commit) || !keep_pulls.contains(pull_request),
        })
        .cloned()
        .collect();
    if stale.is_empty() {
        return Ok(());
    }
    let mut db = _store::open(home)?;
    db.write(|tx| {
        let mut stmt = tx
            .prepare(
                "DELETE FROM review_publications
                 WHERE project = ?1 AND commit_id = ?2 AND destination_kind = ?3 AND pull_request = ?4",
            )
            .map_err(|e| ReviewError::Record(e.to_string()))?;
        for key in &stale {
            let (commit, kind, pr) = key.db_parts();
            let pr_i64 = i64::try_from(pr)
                .map_err(|_| ReviewError::Record(format!("pull request number out of range: {pr}")))?;
            stmt.execute(params![project.as_str(), commit.as_str(), kind, pr_i64])
                .map_err(|e| ReviewError::Record(e.to_string()))?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::super::_recognition::Target;
    use super::*;

    fn sha(ch: char) -> CommitSha {
        CommitSha::parse(&ch.to_string().repeat(40)).expect("valid sha")
    }

    #[test]
    fn upsert_load_match_and_prune_round_trip() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo")?;
        let now: Timestamp = "2030-04-01T12:00:00Z".parse()?;
        let moment = Moment::at(now);
        let name = ContentDigest::of("report v1");
        let c1 = sha('a');
        let c2 = sha('b');

        let pr_row = PublicationRecord::PullReview(PullReviewRecord {
            commit_id: c1.clone(),
            pull_request: 7,
            published: Published {
                verdict: Verdict::Approve,
                name: name.clone(),
                moment,
            },
            review_url: Some("https://github.com/acme/demo/pull/7#pullrequestreview-42".into()),
            written_at: now,
        });
        upsert(&home, &project, &pr_row)?;

        let status_row = PublicationRecord::CommitStatus(CommitStatusRecord {
            commit_id: c1.clone(),
            source: StatusSource::Verdict(Published {
                verdict: Verdict::Approve,
                name: name.clone(),
                moment,
            }),
            state: CommitStatusState::Success,
            description: super::super::_publication::description(&name, moment),
            review_url: Some("https://github.com/acme/demo/pull/7#pullrequestreview-42".into()),
            written_at: now,
        });
        upsert(&home, &project, &status_row)?;

        let hold_row = PublicationRecord::CommitStatus(CommitStatusRecord {
            commit_id: c2.clone(),
            source: StatusSource::GateHold(GateHoldCause::RevisedChangesRequested),
            state: CommitStatusState::Failure,
            description: "held: revised change request".into(),
            review_url: None,
            written_at: now,
        });
        upsert(&home, &project, &hold_row)?;

        let loaded = load_project(&home, &project)?;
        assert_eq!(loaded.len(), 3);
        assert_eq!(
            loaded.get(&PublicationKey::PullReview {
                commit: c1.clone(),
                pull_request: 7,
            }),
            Some(&pr_row)
        );
        let status_loaded = loaded
            .get(&PublicationKey::Status(c1.clone()))
            .and_then(PublicationRecord::as_commit_status)
            .ok_or("missing status row")?;
        let target = Target {
            published: Published {
                verdict: Verdict::Approve,
                name: name.clone(),
                moment,
            },
            body: Some("report v1".into()),
            status_first: false,
            status_override: None,
        };
        let status_target = StatusTarget::Verdict(&target);
        assert!(status_loaded.matches(
            &status_target,
            Some("https://github.com/acme/demo/pull/7#pullrequestreview-42")
        ));
        assert!(!status_loaded.matches(
            &status_target,
            Some("https://github.com/acme/demo/pull/7#pullrequestreview-99")
        ));
        let hold_loaded = loaded
            .get(&PublicationKey::Status(c2.clone()))
            .and_then(PublicationRecord::as_commit_status)
            .ok_or("missing hold row")?;
        assert!(hold_loaded.matches(
            &StatusTarget::GateHold(GateHoldCause::RevisedChangesRequested),
            None
        ));

        prune(
            &home,
            &project,
            &BTreeSet::from([c1.clone()]),
            &BTreeSet::from([7]),
        )?;
        let after = load_project(&home, &project)?;
        assert_eq!(after.len(), 2);
        assert!(!after.contains_key(&PublicationKey::Status(c2)));
        Ok(())
    }
}
