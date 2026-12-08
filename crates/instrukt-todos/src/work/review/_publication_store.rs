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
use jiff::Timestamp;

use super::_publication::Published;
use super::_recognition::Target;
use super::{_store, Moment, ReviewError, Verdict};
use crate::evidence::ContentDigest;

/// Closed destination kind for `review_publications.destination_kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum DestinationKind {
    Status,
    PullReview,
}

impl DestinationKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            DestinationKind::Status => "status",
            DestinationKind::PullReview => "pull_review",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "status" => Some(DestinationKind::Status),
            "pull_review" => Some(DestinationKind::PullReview),
            _ => None,
        }
    }
}

/// Composite lookup key inside one project's `review_publications` table.
pub(super) type PublicationKey = (CommitSha, DestinationKind, u64);

/// One persisted row of `review_publications`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RecordedPublication {
    pub commit_id: CommitSha,
    pub destination_kind: DestinationKind,
    pub pull_request: u64,
    pub verdict: Verdict,
    pub name: ContentDigest,
    pub moment: Moment,
    pub status_state: Option<String>,
    pub status_description: Option<String>,
    pub review_url: Option<String>,
    pub written_at: Timestamp,
}

impl RecordedPublication {
    /// Whether this persisted pull-review row matches `published` on every
    /// contract field `(verdict, name, moment)`.
    pub(super) fn matches_pull_review(&self, published: &Published) -> bool {
        self.destination_kind == DestinationKind::PullReview
            && self.verdict == published.verdict
            && self.name == published.name
            && self.moment == published.moment
    }

    /// Whether this persisted status row matches `target`'s contract fields
    /// `(verdict, name, moment, status_state, status_description)` and, when
    /// `wanted_review_url` is `Some`, its linked `review_url`.
    pub(super) fn matches_status(&self, target: &Target, wanted_review_url: Option<&str>) -> bool {
        if !self.matches_status_ignoring_link(target) {
            return false;
        }
        match wanted_review_url {
            Some(url) => self.review_url.as_deref() == Some(url),
            None => true,
        }
    }

    /// Whether this persisted status row matches `target`'s verdict, name,
    /// moment, state, and description regardless of linked `review_url`.
    pub(super) fn matches_status_ignoring_link(&self, target: &Target) -> bool {
        let (desired_state, desired_desc) = target.desired_status();
        self.destination_kind == DestinationKind::Status
            && self.verdict == target.published.verdict
            && self.name == target.published.name
            && self.moment == target.published.moment
            && self.status_state.as_deref() == Some(desired_state)
            && self.status_description.as_deref() == Some(desired_desc.as_str())
    }
}

/// Lock-free load of every `review_publications` row for `project`.
pub(super) fn load_project(
    home: &Home,
    project: &ProjectSlug,
) -> Result<BTreeMap<PublicationKey, RecordedPublication>, ReviewError> {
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
        let Some(kind) = DestinationKind::parse(&kind_str) else {
            continue;
        };
        let Ok(commit_id) = CommitSha::parse(&commit_str) else {
            continue;
        };
        let Ok(pull_request) = u64::try_from(pr_raw) else {
            continue;
        };
        let Some(verdict) = Verdict::parse(&verdict_str) else {
            continue;
        };
        let Some(moment) = Moment::parse(&moment_str) else {
            continue;
        };
        let Ok(written_at) = written_str.parse::<Timestamp>() else {
            continue;
        };
        let key = (commit_id.clone(), kind, pull_request);
        out.insert(
            key,
            RecordedPublication {
                commit_id,
                destination_kind: kind,
                pull_request,
                verdict,
                name: ContentDigest::new(&name_str),
                moment,
                status_state,
                status_description,
                review_url,
                written_at,
            },
        );
    }
    Ok(out)
}

/// Persists `row` under a short `state/writer.lock` WAL transaction strictly
/// after GitHub has accepted or confirmed the destination.
pub(super) fn upsert(
    home: &Home,
    project: &ProjectSlug,
    row: &RecordedPublication,
) -> Result<(), ReviewError> {
    let pr_i64 = i64::try_from(row.pull_request).map_err(|_| {
        ReviewError::Record(format!(
            "pull request number out of range: {}",
            row.pull_request
        ))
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
                row.commit_id.as_str(),
                row.destination_kind.as_str(),
                pr_i64,
                row.verdict.as_str(),
                row.name.as_str(),
                row.moment.to_string(),
                row.status_state.as_deref(),
                row.status_description.as_deref(),
                row.review_url.as_deref(),
                row.written_at.to_string(),
            ],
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
        .filter(|(commit, kind, pr)| {
            !keep_commits.contains(commit)
                || (*kind == DestinationKind::PullReview && !keep_pulls.contains(pr))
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
        for (commit, kind, pr) in &stale {
            let pr_i64 = i64::try_from(*pr)
                .map_err(|_| ReviewError::Record(format!("pull request number out of range: {pr}")))?;
            stmt.execute(params![project.as_str(), commit.as_str(), kind.as_str(), pr_i64])
                .map_err(|e| ReviewError::Record(e.to_string()))?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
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

        let pr_row = RecordedPublication {
            commit_id: c1.clone(),
            destination_kind: DestinationKind::PullReview,
            pull_request: 7,
            verdict: Verdict::Approve,
            name: name.clone(),
            moment,
            status_state: None,
            status_description: None,
            review_url: Some("https://github.com/acme/demo/pull/7#pullrequestreview-42".into()),
            written_at: now,
        };
        upsert(&home, &project, &pr_row)?;

        let status_row = RecordedPublication {
            commit_id: c1.clone(),
            destination_kind: DestinationKind::Status,
            pull_request: 0,
            verdict: Verdict::Approve,
            name: name.clone(),
            moment,
            status_state: Some("success".into()),
            status_description: Some(super::super::_publication::description(&name, moment)),
            review_url: Some("https://github.com/acme/demo/pull/7#pullrequestreview-42".into()),
            written_at: now,
        };
        upsert(&home, &project, &status_row)?;

        let stale_row = RecordedPublication {
            commit_id: c2.clone(),
            destination_kind: DestinationKind::Status,
            pull_request: 0,
            verdict: Verdict::NeedsWork,
            name: ContentDigest::of("old"),
            moment,
            status_state: Some("failure".into()),
            status_description: Some("old".into()),
            review_url: None,
            written_at: now,
        };
        upsert(&home, &project, &stale_row)?;

        let loaded = load_project(&home, &project)?;
        assert_eq!(loaded.len(), 3);
        assert_eq!(
            loaded.get(&(c1.clone(), DestinationKind::PullReview, 7)),
            Some(&pr_row)
        );
        let status_loaded = loaded
            .get(&(c1.clone(), DestinationKind::Status, 0))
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
        assert!(status_loaded.matches_status(
            &target,
            Some("https://github.com/acme/demo/pull/7#pullrequestreview-42")
        ));
        assert!(!status_loaded.matches_status(
            &target,
            Some("https://github.com/acme/demo/pull/7#pullrequestreview-99")
        ));

        prune(
            &home,
            &project,
            &BTreeSet::from([c1.clone()]),
            &BTreeSet::from([7]),
        )?;
        let after = load_project(&home, &project)?;
        assert_eq!(after.len(), 2);
        assert!(!after.contains_key(&(c2, DestinationKind::Status, 0)));
        Ok(())
    }
}
