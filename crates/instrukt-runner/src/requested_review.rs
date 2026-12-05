//! Requested review (`project/instrukt/spec/feature/runner/requested-review`):
//! an authoring session asks for the independent review of an exact
//! committed worktree head by naming its coordinates only.
//!
//! One entry, [`ask`], runs admission (Form, Events, Procedure, Placement,
//! Cleanliness, Range, Review state — including fail-closed liveness check of
//! the recording standing reviewer on disputes — and Request), appends
//! `Event::ReviewRequested` to `state/instrukt.db`'s `events` table, announces
//! it immediately to local NATS, and returns the slim event-backed [`Reply`].
//! Standard standing delivery (`procedure-activation`) routes the event to the
//! branch's `commit-reviewer` session keyed by
//! `repository_ref:<project>/refs/heads/<branch>`, and `review-delivery`
//! returns recorded `runner.review_recorded` verdicts to the asking session.

mod _admission;

use std::path::{Path, PathBuf};

use instrukt_core::config::{Configuration, REVIEW_PROCEDURE};
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef};
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use jiff::Timestamp;
use serde::Serialize;
use sha2::{Digest as _, Sha256};

pub use _admission::{Coordinate, Coordinates, FormRefusal, Kind, RawCoordinates, SourcePointer};

use crate::event_log::DbEventLog;
use crate::events::{AppendOutcome, Event, EventRef, ReferenceKind};
use crate::interfaces::{HeadVerdicts, ProjectRef, VerdictStanding};
use crate::runtime::Presence;
use crate::sessions::SessionState;
use crate::state::{self, RunnerState};

/// The admission check that refused an ask
/// (`requested-review`, Admission).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Placement,
    Cleanliness,
    Range,
    ReviewState,
    Request,
    Events,
    Procedure,
}

impl Check {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Placement => "placement",
            Self::Cleanliness => "cleanliness",
            Self::Range => "range",
            Self::ReviewState => "review_state",
            Self::Request => "request",
            Self::Events => "events",
            Self::Procedure => "procedure",
        }
    }
}

/// Why an ask was not admitted or not recorded.
#[derive(Debug, thiserror::Error)]
pub enum AskError {
    /// A value does not have its coordinate's form.
    #[error(transparent)]
    Form(#[from] FormRefusal),
    /// An admission check refused it; the message names what was found and
    /// the door.
    #[error("{message}")]
    Refused { check: Check, message: String },
    /// What admission or recording reads could not be read or written.
    #[error("{0}")]
    Failed(String),
}

fn refused(check: Check, message: impl Into<String>) -> AskError {
    AskError::Refused {
        check,
        message: message.into(),
    }
}

fn failed(error: impl std::fmt::Display) -> AskError {
    AskError::Failed(error.to_string())
}

/// What an ask is made in: the home, the configuration where the caller
/// stands, the project, and work's answers.
pub struct AskContext<'a> {
    pub home: &'a Home,
    pub config: &'a Configuration,
    pub env: &'a instrukt_core::config::Env,
    pub runtimes: &'a crate::runtime::RuntimeRegistry,
    /// The project the caller stands in, at the caller's worktree root.
    pub project: &'a ProjectRef,
    pub verdicts: &'a dyn HeadVerdicts,
    /// The session that asked, when one resolved for the caller.
    pub asker: Option<SessionRef>,
    pub now: Timestamp,
}

/// What the requester receives (`requested-review`, What the requester
/// receives).
#[derive(Debug, Clone, Serialize)]
pub struct Reply {
    pub event_id: String,
    pub head: CommitSha,
    pub base: CommitSha,
    pub kind: &'static str,
    pub subject: String,
    /// The identical ask was already recorded in the event log.
    pub repeated: bool,
    pub asker: Option<SessionRef>,
    pub report: PathBuf,
    /// Where the verdict shows once the reviewer records it.
    pub show: String,
}

/// Asks for the independent review of the head `coordinates` name.
pub fn ask(context: &AskContext<'_>, coordinates: Coordinates) -> Result<Reply, AskError> {
    let slug = &context.project.slug;
    let head = &coordinates.head;
    let result = ask_inner(context, &coordinates);
    if let Err(AskError::Refused { check, message }) = &result {
        tracing::warn!(
            event = "requested_review_refused",
            project = %slug,
            head = %head,
            check = check.as_str(),
            reason = %message
        );
    }
    result
}

fn ask_inner(context: &AskContext<'_>, coordinates: &Coordinates) -> Result<Reply, AskError> {
    let kind = coordinates.kind()?;
    let slug = &context.project.slug;
    let head = &coordinates.head;
    _admission::events(context.config)?;
    _admission::procedure(context.home)?;
    let checkout = registered_checkout(context.home, slug)?;
    _admission::placement(&checkout, coordinates)?;
    _admission::cleanliness(&coordinates.worktree)?;
    let verdict = context
        .verdicts
        .head_verdict(context.project, head)
        .map_err(AskError::Failed)?;
    _admission::range(coordinates, verdict.pinned_base.as_ref())?;
    _admission::review_state(kind, head, &verdict.standing)?;

    let state = RunnerState::new(context.home);
    let subject = EventRef::new(
        ReferenceKind::RepositoryRef,
        &format!("{slug}/refs/heads/{}", coordinates.branch),
    )
    .map_err(failed)?
    .to_string();

    if kind == Kind::Dispute {
        let dispute_failure =
            verify_dispute_reviewer_live(context, &state, slug, &subject, &verdict.standing)?;
        let detail = dispute_failure.as_ref().map(ToString::to_string);
        _admission::dispute_recorder(head, &verdict.standing, detail.as_deref())?;
    }

    let requests = crate::review::requests(&state, slug, head).map_err(failed)?;
    _admission::request(head, &requests)?;

    let prior_report_digest = coordinates
        .prior_report
        .as_deref()
        .map(file_digest)
        .transpose()?;
    let disposition_digest = coordinates
        .disposition
        .as_deref()
        .map(file_digest)
        .transpose()?;
    let challenged_version = match (kind, &verdict.standing) {
        (Kind::Dispute, VerdictStanding::Stands { version, .. }) => Some(*version),
        _ => None,
    };

    let event = Event::ReviewRequested {
        project: slug.clone(),
        kind: kind.to_event_kind(),
        worktree: coordinates.worktree.display().to_string(),
        branch: coordinates.branch.clone(),
        head: head.clone(),
        base: coordinates.base.clone(),
        report: coordinates.report.display().to_string(),
        prior_report: coordinates
            .prior_report
            .as_ref()
            .map(|p| p.display().to_string()),
        prior_report_digest,
        disposition: coordinates
            .disposition
            .as_ref()
            .map(|p| p.display().to_string()),
        disposition_digest,
        challenged_version,
        sources: coordinates
            .sources
            .iter()
            .map(ToString::to_string)
            .collect(),
        asker: context.asker.clone(),
    };
    let event_id = event.occurrence_id();
    let log = DbEventLog::new(state, context.now);
    let outcome = log.log(&event).map_err(failed)?;
    let repeated = outcome == AppendOutcome::AlreadyLogged;

    crate::transport::announce(context.home, context.now);

    Ok(Reply {
        event_id,
        head: head.clone(),
        base: coordinates.base.clone(),
        kind: kind.as_str(),
        subject,
        repeated,
        asker: context.asker.clone(),
        report: coordinates.report.clone(),
        show: format!("instrukt review show {head}"),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
enum DisputeRefusal {
    #[error("but no standing reviewer session is recorded for branch subject `{subject}`")]
    NoStandingReviewer { subject: String },
    #[error(
        "but branch subject `{subject}` is currently held by standing reviewer `{current}` rather than `{recorder}`"
    )]
    StandingReviewerMismatch {
        subject: String,
        current: String,
        recorder: SessionRef,
    },
    #[error(
        "but runtime `{runtime}` could not be reached to confirm `{recorder}` is live ({detail})"
    )]
    RuntimeUnreachable {
        runtime: String,
        recorder: SessionRef,
        detail: String,
    },
    #[error(
        "but that reviewer session is no longer live (presence: {presence:?}, state: {state:?})"
    )]
    ReviewerNotLive {
        presence: Presence,
        state: SessionState,
    },
    #[error("but that reviewer session could not be confirmed live in its runtime ({detail})")]
    RuntimeReadFailed { detail: String },
}

/// Fail-closed verification for `Kind::Dispute`: checks that the standing
/// reviewer recorded in `procedure_responsibilities` for
/// `(REVIEW_PROCEDURE, project:<slug>, subject)` equals `recorder`, and that
/// the runtime still reports `recorder` as `Presence::Present` and not
/// `SessionState::Gone`. Returns `Ok(None)` when live and matching, or
/// `Ok(Some(refusal))` for any mismatch, absence, terminal state, or runtime
/// read error.
fn verify_dispute_reviewer_live(
    context: &AskContext<'_>,
    state: &RunnerState,
    slug: &ProjectSlug,
    subject: &str,
    standing: &VerdictStanding,
) -> Result<Option<DisputeRefusal>, AskError> {
    let VerdictStanding::Stands { recorder, .. } = standing else {
        return Ok(None);
    };
    let recorded_session = state
        .read(|conn, path| {
            conn.query_row(
                "SELECT session FROM procedure_responsibilities
                 WHERE procedure = ?1 AND exact_home = ?2 AND subject = ?3",
                params![REVIEW_PROCEDURE, format!("project:{slug}"), subject],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(state::sql(path))
        })
        .map_err(failed)?
        .flatten()
        .flatten();
    let expected = recorder.to_string();
    match recorded_session.as_deref() {
        Some(session) if session == expected => {}
        Some(other) => {
            return Ok(Some(DisputeRefusal::StandingReviewerMismatch {
                subject: subject.to_owned(),
                current: other.to_owned(),
                recorder: recorder.clone(),
            }));
        }
        None => {
            return Ok(Some(DisputeRefusal::NoStandingReviewer {
                subject: subject.to_owned(),
            }));
        }
    }
    let adapter = match context
        .runtimes
        .adapter(recorder.runtime.as_str(), context.env)
    {
        Ok(adapter) => adapter,
        Err(error) => {
            return Ok(Some(DisputeRefusal::RuntimeUnreachable {
                runtime: recorder.runtime.as_str().to_owned(),
                recorder: recorder.clone(),
                detail: error.to_string(),
            }));
        }
    };
    match adapter.read_state(recorder) {
        Ok(thread)
            if thread.lifecycle.presence() == Presence::Present
                && thread.lifecycle.state() != SessionState::Gone =>
        {
            Ok(None)
        }
        Ok(thread) => Ok(Some(DisputeRefusal::ReviewerNotLive {
            presence: thread.lifecycle.presence(),
            state: thread.lifecycle.state(),
        })),
        Err(error) => Ok(Some(DisputeRefusal::RuntimeReadFailed {
            detail: error.to_string(),
        })),
    }
}

fn file_digest(path: &Path) -> Result<String, AskError> {
    let bytes = std::fs::read(path).map_err(failed)?;
    Ok(format!("sha256:{}", hex::encode(Sha256::digest(&bytes))))
}

/// The project's registered checkout, used to validate linked worktrees.
fn registered_checkout(home: &Home, slug: &ProjectSlug) -> Result<PathBuf, AskError> {
    instrukt_core::publication::PublishedRecord::load(home, slug)
        .map_err(failed)?
        .map(|record| record.checkout)
        .ok_or_else(|| {
            refused(
                Check::Placement,
                format!(
                    "project {slug} has no registered checkout on this computer; publish it with `instrukt sync` in its checkout"
                ),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interfaces::{HeadVerdict, HeadVerdictValue};
    use crate::runtime::RuntimeRegistry;

    struct StubVerdicts(VerdictStanding);
    impl HeadVerdicts for StubVerdicts {
        fn head_verdict(&self, _: &ProjectRef, head: &CommitSha) -> Result<HeadVerdict, String> {
            Ok(HeadVerdict {
                standing: self.0.clone(),
                pinned_base: Some(head.clone()),
            })
        }
    }

    #[test]
    fn dispute_verification_fails_closed_when_responsibility_missing_mismatched_or_unreachable() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let slug = ProjectSlug::parse("demo").unwrap();
        let subject = "repository_ref:demo/refs/heads/feature";
        let recorder = SessionRef::parse("t3:rev-1").unwrap();
        let standing = VerdictStanding::Stands {
            verdict: HeadVerdictValue::NeedsWork,
            version: 1,
            recorder: recorder.clone(),
        };
        let config = Configuration::load(&home, None).unwrap();
        let env = instrukt_core::config::Env::default();
        let runtimes = RuntimeRegistry::new();
        let project = ProjectRef {
            slug: slug.clone(),
            root: dir.path().to_path_buf(),
        };
        let verdicts = StubVerdicts(standing.clone());
        let ctx = AskContext {
            home: &home,
            config: &config,
            env: &env,
            runtimes: &runtimes,
            project: &project,
            verdicts: &verdicts,
            asker: None,
            now: "2026-12-05T12:00:00Z".parse().unwrap(),
        };

        // 1. No responsibility row recorded -> refused fail-closed.
        let missing =
            verify_dispute_reviewer_live(&ctx, &state, &slug, subject, &standing).unwrap();
        assert_eq!(
            missing,
            Some(DisputeRefusal::NoStandingReviewer {
                subject: subject.to_owned(),
            })
        );

        // 2. Mismatched standing session recorded -> refused fail-closed.
        state
            .write::<_, crate::state::StateError>(|tx| {
                tx.execute(
                    "INSERT INTO procedure_responsibilities
                     (responsibility, procedure, exact_home, subject, generation, semantic_key, checkout, declaration, request, session)
                     VALUES ('r1', ?1, 'project:demo', ?2, 1, 'r1', '/tmp', '{}', '{}', 't3:rev-other')",
                    params![REVIEW_PROCEDURE, subject],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
                Ok(())
            })
            .unwrap();
        let mismatched =
            verify_dispute_reviewer_live(&ctx, &state, &slug, subject, &standing).unwrap();
        assert_eq!(
            mismatched,
            Some(DisputeRefusal::StandingReviewerMismatch {
                subject: subject.to_owned(),
                current: "t3:rev-other".to_owned(),
                recorder: recorder.clone(),
            })
        );

        // 3. Matching responsibility recorded, but runtime adapter unavailable -> refused fail-closed.
        state
            .write::<_, crate::state::StateError>(|tx| {
                tx.execute(
                    "UPDATE procedure_responsibilities SET session = 't3:rev-1' WHERE responsibility = 'r1'",
                    [],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
                Ok(())
            })
            .unwrap();
        let unreachable =
            verify_dispute_reviewer_live(&ctx, &state, &slug, subject, &standing).unwrap();
        assert!(matches!(
            unreachable,
            Some(DisputeRefusal::RuntimeUnreachable {
                runtime,
                recorder: ref rec,
                ..
            }) if runtime == "t3" && rec == &recorder
        ));
    }
}
