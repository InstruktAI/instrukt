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
    let default_subject = EventRef::new(
        ReferenceKind::RepositoryRef,
        &format!("{slug}/refs/heads/{}", coordinates.branch),
    )
    .map_err(failed)?
    .to_string();

    let prior_report_bytes = coordinates
        .prior_report
        .as_deref()
        .map(read_bytes)
        .transpose()?;
    let prior_report_digest = prior_report_bytes.as_deref().map(bytes_digest);
    let disposition_digest = coordinates
        .disposition
        .as_deref()
        .map(read_bytes)
        .transpose()?
        .map(|bytes| bytes_digest(&bytes));

    let resolved_subject = match kind {
        Kind::Review => default_subject.clone(),
        Kind::ReReview => resolve_rereview_subject(
            context,
            &state,
            slug,
            head,
            coordinates.prior_report.as_deref(),
            prior_report_bytes.as_deref(),
            &default_subject,
        )?,
        Kind::Dispute => match resolve_dispute_subject(context, &state, slug, &verdict.standing)? {
            Ok(subject) => subject,
            Err(refusal) => {
                let detail = refusal.to_string();
                _admission::dispute_recorder(head, &verdict.standing, Some(&detail))?;
                return Err(refused(Check::ReviewState, detail));
            }
        },
    };
    let routing_subject = (resolved_subject != default_subject).then(|| resolved_subject.clone());

    let requests = crate::review::requests(&state, slug, head).map_err(failed)?;
    _admission::request(head, &requests)?;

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
        routing_subject,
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
        subject: resolved_subject,
        repeated,
        asker: context.asker.clone(),
        report: coordinates.report.clone(),
        show: format!("instrukt review show {head}"),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
enum DisputeRefusal {
    #[error(
        "but no standing commit-reviewer responsibility in project `{project}` currently holds `{recorder}`"
    )]
    NoStandingReviewer {
        project: ProjectSlug,
        recorder: SessionRef,
    },
    #[error("but standing reviewer `{recorder}` on subject `{subject}` is terminal ({terminal})")]
    ResponsibilityTerminal {
        subject: String,
        recorder: SessionRef,
        terminal: String,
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

/// Looks up the standing `commit-reviewer` responsibility holding `recorder`
/// within `project:<slug>`, preferring a non-terminal row when present.
fn lookup_standing_reviewer_responsibility(
    state: &RunnerState,
    slug: &ProjectSlug,
    recorder: &SessionRef,
) -> Result<Option<(String, Option<String>)>, AskError> {
    state
        .read(|conn, path| {
            conn.query_row(
                "SELECT subject, terminal
                 FROM procedure_responsibilities
                 WHERE procedure = ?1
                   AND exact_home = ?2
                   AND session = ?3
                   AND subject IS NOT NULL
                 ORDER BY (terminal IS NULL) DESC, responsibility ASC
                 LIMIT 1",
                params![
                    REVIEW_PROCEDURE,
                    format!("project:{slug}"),
                    recorder.to_string()
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()
            .map_err(state::sql(path))
        })
        .map_err(failed)
        .map(Option::flatten)
}

/// Traces the earlier head named by `--prior-report`: first via Work's report
/// digest lookup (`HeadVerdicts::commit_with_report`), falling back to the
/// latest logged `runner.review_requested` event for `slug` whose canonical
/// `report` path matches `prior_path`.
fn trace_earlier_head(
    context: &AskContext<'_>,
    state: &RunnerState,
    slug: &ProjectSlug,
    current_head: &CommitSha,
    prior_path: Option<&Path>,
    prior_bytes: Option<&[u8]>,
) -> Result<Option<CommitSha>, AskError> {
    if let Some(bytes) = prior_bytes
        && let Ok(text) = std::str::from_utf8(bytes)
        && let Some(earlier) = context
            .verdicts
            .commit_with_report(context.project, text)
            .map_err(AskError::Failed)?
        && &earlier != current_head
    {
        return Ok(Some(earlier));
    }
    let Some(prior_path) = prior_path else {
        return Ok(None);
    };
    let canonical_prior = std::fs::canonicalize(prior_path).unwrap_or_else(|_| prior_path.into());
    let candidates: Vec<(String, String)> = state
        .read(|conn, path| {
            let sql = state::sql(path);
            let mut stmt = conn
                .prepare(
                    "SELECT json_extract(payload, '$.head'), json_extract(payload, '$.report')
                     FROM events
                     WHERE name = ?1 AND project = ?2
                     ORDER BY seq DESC",
                )
                .map_err(&sql)?;
            let rows = stmt
                .query_map(params![Event::REVIEW_REQUESTED, slug.as_str()], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                })
                .map_err(&sql)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(&sql)?;
            Ok(rows
                .into_iter()
                .filter_map(|(head, report)| Some((head?, report?)))
                .collect())
        })
        .map_err(failed)?
        .unwrap_or_default();
    for (row_head, row_report) in candidates {
        if row_head == current_head.as_str() {
            continue;
        }
        let canonical_report =
            std::fs::canonicalize(&row_report).unwrap_or_else(|_| PathBuf::from(&row_report));
        if canonical_report == canonical_prior
            && let Ok(sha) = CommitSha::parse(&row_head)
        {
            return Ok(Some(sha));
        }
    }
    Ok(None)
}

/// Resolves the routing subject for `Kind::ReReview`: preserves the continuing
/// standing reviewer across branch changes or renames when live, falls back to
/// `default_subject` with structured telemetry when reuse is confirmed
/// impossible, and returns `AskError::Failed` on runtime transport/read error.
fn resolve_rereview_subject(
    context: &AskContext<'_>,
    state: &RunnerState,
    slug: &ProjectSlug,
    head: &CommitSha,
    prior_path: Option<&Path>,
    prior_bytes: Option<&[u8]>,
    default_subject: &str,
) -> Result<String, AskError> {
    let Some(earlier) = trace_earlier_head(context, state, slug, head, prior_path, prior_bytes)?
    else {
        tracing::info!(
            event = "requested_review_reuse_impossible",
            project = %slug,
            head = %head,
            reason = "earlier_head_not_traced"
        );
        return Ok(default_subject.to_owned());
    };
    let earlier_verdict = context
        .verdicts
        .head_verdict(context.project, &earlier)
        .map_err(AskError::Failed)?;
    let VerdictStanding::Stands { recorder, .. } = earlier_verdict.standing else {
        tracing::info!(
            event = "requested_review_reuse_impossible",
            project = %slug,
            head = %head,
            earlier_head = %earlier,
            reason = "earlier_verdict_not_standing"
        );
        return Ok(default_subject.to_owned());
    };
    let Some((standing_subject, terminal)) =
        lookup_standing_reviewer_responsibility(state, slug, &recorder)?
    else {
        tracing::info!(
            event = "requested_review_reuse_impossible",
            project = %slug,
            head = %head,
            earlier_head = %earlier,
            recorder = %recorder,
            reason = "not_standing_reviewer"
        );
        return Ok(default_subject.to_owned());
    };
    if let Some(terminal) = terminal {
        tracing::info!(
            event = "requested_review_reuse_impossible",
            project = %slug,
            head = %head,
            earlier_head = %earlier,
            recorder = %recorder,
            subject = %standing_subject,
            reason = "responsibility_terminal",
            terminal
        );
        return Ok(default_subject.to_owned());
    }
    let adapter = context
        .runtimes
        .adapter(recorder.runtime.as_str(), context.env)
        .map_err(failed)?;
    let thread = adapter.read_state(&recorder).map_err(failed)?;
    if thread.lifecycle.presence() == Presence::Present
        && thread.lifecycle.state() != SessionState::Gone
    {
        return Ok(standing_subject);
    }
    tracing::info!(
        event = "requested_review_reuse_impossible",
        project = %slug,
        head = %head,
        earlier_head = %earlier,
        recorder = %recorder,
        subject = %standing_subject,
        reason = "reviewer_not_live",
        presence = ?thread.lifecycle.presence(),
        state = ?thread.lifecycle.state()
    );
    Ok(default_subject.to_owned())
}

/// Fail-closed resolution for `Kind::Dispute`: requires `recorder` to hold an
/// active, non-terminal standing `commit-reviewer` responsibility in
/// `project:<slug>` and to be reported live (`Presence::Present` and not
/// `SessionState::Gone`) by its runtime. Returns that responsibility's
/// `subject` when live, or `Err(DisputeRefusal)` otherwise.
fn resolve_dispute_subject(
    context: &AskContext<'_>,
    state: &RunnerState,
    slug: &ProjectSlug,
    standing: &VerdictStanding,
) -> Result<Result<String, DisputeRefusal>, AskError> {
    let VerdictStanding::Stands { recorder, .. } = standing else {
        return Err(failed("dispute requires a standing verdict"));
    };
    let Some((standing_subject, terminal)) =
        lookup_standing_reviewer_responsibility(state, slug, recorder)?
    else {
        return Ok(Err(DisputeRefusal::NoStandingReviewer {
            project: slug.clone(),
            recorder: recorder.clone(),
        }));
    };
    if let Some(terminal) = terminal {
        return Ok(Err(DisputeRefusal::ResponsibilityTerminal {
            subject: standing_subject,
            recorder: recorder.clone(),
            terminal,
        }));
    }
    let adapter = match context
        .runtimes
        .adapter(recorder.runtime.as_str(), context.env)
    {
        Ok(adapter) => adapter,
        Err(error) => {
            return Ok(Err(DisputeRefusal::RuntimeUnreachable {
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
            Ok(Ok(standing_subject))
        }
        Ok(thread) => Ok(Err(DisputeRefusal::ReviewerNotLive {
            presence: thread.lifecycle.presence(),
            state: thread.lifecycle.state(),
        })),
        Err(error) => Ok(Err(DisputeRefusal::RuntimeReadFailed {
            detail: error.to_string(),
        })),
    }
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, AskError> {
    std::fs::read(path).map_err(failed)
}

fn bytes_digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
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
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use instrukt_core::config::{AgentSelection, Env};
    use instrukt_core::interfaces::CallerIdentityLookup;
    use instrukt_runtime::{
        Capability, Conversation, DeliveryRealization, DispatchError, ExecutionRootMode,
        ExecutionRootStatus, ProviderSnapshot, RuntimeAdapter, RuntimeError, RuntimeFactory,
        RuntimeStart, SelectionOperation, SendEvidence, Thread, ThreadLifecycle,
    };

    use super::*;
    use crate::events::RequestedReviewKind;
    use crate::interfaces::{HeadVerdict, HeadVerdictValue};
    use crate::runtime::RuntimeRegistry;

    struct StubVerdicts {
        standings: BTreeMap<CommitSha, VerdictStanding>,
        by_report: BTreeMap<String, CommitSha>,
    }

    impl StubVerdicts {
        fn new() -> Self {
            Self {
                standings: BTreeMap::new(),
                by_report: BTreeMap::new(),
            }
        }
    }

    impl HeadVerdicts for StubVerdicts {
        fn head_verdict(&self, _: &ProjectRef, head: &CommitSha) -> Result<HeadVerdict, String> {
            Ok(HeadVerdict {
                standing: self
                    .standings
                    .get(head)
                    .cloned()
                    .unwrap_or(VerdictStanding::Nothing),
                pinned_base: Some(head.clone()),
            })
        }

        fn commit_with_report(
            &self,
            _: &ProjectRef,
            report: &str,
        ) -> Result<Option<CommitSha>, String> {
            Ok(self.by_report.get(report).cloned())
        }
    }

    #[derive(Clone)]
    enum ReadOutcome {
        Lifecycle(ThreadLifecycle),
        Error(&'static str),
    }

    struct StubAdapter {
        outcome: ReadOutcome,
    }

    impl CallerIdentityLookup for StubAdapter {
        fn lookup_caller(&self, _env: &Env) -> Option<instrukt_core::interfaces::CallerIdentity> {
            None
        }
        fn caller_variables(&self) -> &'static [&'static str] {
            &[]
        }
    }

    impl RuntimeAdapter for StubAdapter {
        fn runtime_name(&self) -> &'static str {
            "t3"
        }
        fn provider_snapshot(&self, _home: &Home) -> Result<ProviderSnapshot, RuntimeError> {
            Err(RuntimeError::Refused("unused".into()))
        }
        fn selection_realization(&self, _operation: SelectionOperation) -> String {
            String::new()
        }
        fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
            selection.clone()
        }
        fn launch_scope(&self, _home: &Home) -> String {
            String::new()
        }
        fn resolve_launch(
            &self,
            request: &RuntimeStart,
            _existing: Option<&SessionRef>,
        ) -> Result<RuntimeStart, RuntimeError> {
            Ok(request.clone())
        }
        fn accepted_start(&self, _request: &RuntimeStart) -> Result<bool, RuntimeError> {
            Ok(false)
        }
        fn create_thread(&self, _request: &RuntimeStart) -> Result<SessionRef, RuntimeError> {
            Err(RuntimeError::Refused("unused".into()))
        }
        fn verify_start(&self, _req: &RuntimeStart, _t: &Thread) -> Result<(), RuntimeError> {
            Ok(())
        }
        fn verify_placement(&self, _req: &RuntimeStart, _t: &Thread) -> Result<(), RuntimeError> {
            Ok(())
        }
        fn verify_thread_project(
            &self,
            _checkout: &Path,
            _t: &Thread,
            _key: Option<&str>,
        ) -> Result<(), RuntimeError> {
            Ok(())
        }
        fn execution_root(
            &self,
            _root: &Path,
            _mode: ExecutionRootMode,
        ) -> Result<ExecutionRootStatus, RuntimeError> {
            Err(RuntimeError::Refused("unused".into()))
        }
        fn delivery_realization(&self) -> DeliveryRealization {
            DeliveryRealization::Queued
        }
        fn supports(&self, _capability: Capability) -> bool {
            false
        }
        fn observe_send(
            &self,
            _session: &SessionRef,
            _text: &str,
            _command_id: Option<&str>,
        ) -> Result<SendEvidence, RuntimeError> {
            Ok(SendEvidence::Unresolved)
        }
        fn list(&self, _checkout: &Path) -> Result<Vec<Thread>, RuntimeError> {
            Ok(Vec::new())
        }
        fn dispatch_send(
            &self,
            _session: &SessionRef,
            _command_id: &str,
            _text: &str,
            _before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
        ) -> Result<(), DispatchError> {
            Ok(())
        }
        fn send(&self, _session: &SessionRef, _text: &str) -> Result<(), RuntimeError> {
            Ok(())
        }
        fn read_state(&self, session: &SessionRef) -> Result<Thread, RuntimeError> {
            match &self.outcome {
                ReadOutcome::Lifecycle(lifecycle) => Ok(Thread {
                    session: session.clone(),
                    project_id: None,
                    title: None,
                    semantic_key: None,
                    lifecycle: lifecycle.clone(),
                    branch: None,
                    worktree: None,
                    provider: None,
                    model: None,
                    interrupted: false,
                    settled: false,
                    settled_at: None,
                    native_status: "idle".into(),
                    run_id: None,
                    recent_turns: Vec::new(),
                    activity: None,
                    native_details: serde_json::Value::Null,
                }),
                ReadOutcome::Error(msg) => Err(RuntimeError::Refused((*msg).into())),
            }
        }
        fn read_conversation(&self, _session: &SessionRef) -> Result<Conversation, RuntimeError> {
            Err(RuntimeError::Refused("unused".into()))
        }
    }

    struct StubFactory(ReadOutcome);
    impl RuntimeFactory for StubFactory {
        fn runtime_name(&self) -> &'static str {
            "t3"
        }
        fn create(&self, _env: &Env) -> Arc<dyn RuntimeAdapter> {
            Arc::new(StubAdapter {
                outcome: self.0.clone(),
            })
        }
    }

    fn registry_with(outcome: ReadOutcome) -> RuntimeRegistry {
        let mut reg = RuntimeRegistry::new();
        reg.register(Arc::new(StubFactory(outcome)));
        reg
    }

    fn sha(ch: char) -> CommitSha {
        CommitSha::parse(&ch.to_string().repeat(40)).unwrap()
    }

    fn seed_responsibility(
        state: &RunnerState,
        id: &str,
        subject: &str,
        session: &str,
        terminal: Option<&str>,
    ) {
        state
            .write::<_, crate::state::StateError>(|tx| {
                tx.execute(
                    "INSERT INTO procedure_responsibilities
                     (responsibility, procedure, exact_home, subject, generation, semantic_key, checkout, declaration, request, session, terminal)
                     VALUES (?1, ?2, 'project:demo', ?3, 1, ?1, '/tmp', '{}', '{}', ?4, ?5)",
                    params![id, REVIEW_PROCEDURE, subject, session, terminal],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
                Ok(())
            })
            .unwrap();
    }

    fn test_ctx<'a>(
        home: &'a Home,
        config: &'a Configuration,
        env: &'a Env,
        runtimes: &'a RuntimeRegistry,
        project: &'a ProjectRef,
        verdicts: &'a dyn HeadVerdicts,
        now: Timestamp,
    ) -> AskContext<'a> {
        AskContext {
            home,
            config,
            env,
            runtimes,
            project,
            verdicts,
            asker: None,
            now,
        }
    }

    #[test]
    fn dispute_resolution_routes_across_branches_and_fails_closed_when_unusable() {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let slug = ProjectSlug::parse("demo").unwrap();
        let original_subject = "repository_ref:demo/refs/heads/feature-old";
        let recorder = SessionRef::parse("t3:rev-1").unwrap();
        let standing = VerdictStanding::Stands {
            verdict: HeadVerdictValue::NeedsWork,
            version: 1,
            recorder: recorder.clone(),
        };
        let config = Configuration::load(&home, None).unwrap();
        let env = Env::default();
        let project = ProjectRef {
            slug: slug.clone(),
            root: dir.path().to_path_buf(),
        };
        let verdicts = StubVerdicts::new();
        let now: Timestamp = "2026-12-05T12:00:00Z".parse().unwrap();

        // 1. No standing responsibility for recorder in project -> refused fail-closed.
        let empty = RuntimeRegistry::new();
        let ctx_empty = test_ctx(&home, &config, &env, &empty, &project, &verdicts, now);
        assert_eq!(
            resolve_dispute_subject(&ctx_empty, &state, &slug, &standing).unwrap(),
            Err(DisputeRefusal::NoStandingReviewer {
                project: slug.clone(),
                recorder: recorder.clone(),
            })
        );

        // 2. Terminal standing responsibility -> refused fail-closed.
        seed_responsibility(
            &state,
            "r-term",
            original_subject,
            "t3:rev-1",
            Some("ended"),
        );
        assert_eq!(
            resolve_dispute_subject(&ctx_empty, &state, &slug, &standing).unwrap(),
            Err(DisputeRefusal::ResponsibilityTerminal {
                subject: original_subject.to_owned(),
                recorder: recorder.clone(),
                terminal: "ended".to_owned(),
            })
        );

        // 3. Active responsibility but runtime adapter missing -> refused fail-closed.
        seed_responsibility(&state, "r-live", original_subject, "t3:rev-1", None);
        assert!(matches!(
            resolve_dispute_subject(&ctx_empty, &state, &slug, &standing).unwrap(),
            Err(DisputeRefusal::RuntimeUnreachable { runtime, recorder: ref rec, .. })
                if runtime == "t3" && rec == &recorder
        ));

        // 4. Active responsibility + live runtime -> resolves original standing subject across branches.
        let live = registry_with(ReadOutcome::Lifecycle(ThreadLifecycle::InputReady));
        let ctx_live = test_ctx(&home, &config, &env, &live, &project, &verdicts, now);
        assert_eq!(
            resolve_dispute_subject(&ctx_live, &state, &slug, &standing).unwrap(),
            Ok(original_subject.to_owned())
        );

        // 5. Active responsibility + archived runtime session -> refused fail-closed.
        let archived = registry_with(ReadOutcome::Lifecycle(ThreadLifecycle::Archived));
        let ctx_archived = test_ctx(&home, &config, &env, &archived, &project, &verdicts, now);
        assert_eq!(
            resolve_dispute_subject(&ctx_archived, &state, &slug, &standing).unwrap(),
            Err(DisputeRefusal::ReviewerNotLive {
                presence: Presence::Archived,
                state: SessionState::Gone,
            })
        );
    }

    #[test]
    fn rereview_subject_traces_digest_or_canonical_report_and_propagates_runtime_errors() {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let slug = ProjectSlug::parse("demo").unwrap();
        let original_subject = "repository_ref:demo/refs/heads/feature-old";
        let renamed_subject = "repository_ref:demo/refs/heads/feature-renamed";
        let earlier = sha('a');
        let fixed = sha('b');
        let base = sha('c');
        let recorder = SessionRef::parse("t3:rev-1").unwrap();
        let report_path = dir.path().join("prior.md");
        instrukt_core::fsx::write(&report_path, b"# Prior findings\n").unwrap();

        let mut verdicts = StubVerdicts::new();
        verdicts.standings.insert(
            earlier.clone(),
            VerdictStanding::Stands {
                verdict: HeadVerdictValue::NeedsWork,
                version: 1,
                recorder: recorder.clone(),
            },
        );
        verdicts
            .by_report
            .insert("# Prior findings\n".into(), earlier.clone());

        seed_responsibility(&state, "r1", original_subject, "t3:rev-1", None);

        let config = Configuration::load(&home, None).unwrap();
        let env = Env::default();
        let project = ProjectRef {
            slug: slug.clone(),
            root: dir.path().to_path_buf(),
        };
        let now: Timestamp = "2026-12-05T12:00:00Z".parse().unwrap();

        // 1. Digest lookup finds earlier head and routes to original standing subject across rename.
        let live = registry_with(ReadOutcome::Lifecycle(ThreadLifecycle::InputReady));
        let ctx_live = test_ctx(&home, &config, &env, &live, &project, &verdicts, now);
        let routed = resolve_rereview_subject(
            &ctx_live,
            &state,
            &slug,
            &fixed,
            Some(&report_path),
            Some(b"# Prior findings\n"),
            renamed_subject,
        )
        .unwrap();
        assert_eq!(routed, original_subject);

        // 2. Archived reviewer -> confirmed reuse impossible -> falls back to renamed branch subject.
        let archived = registry_with(ReadOutcome::Lifecycle(ThreadLifecycle::Archived));
        let ctx_archived = test_ctx(&home, &config, &env, &archived, &project, &verdicts, now);
        let fallback = resolve_rereview_subject(
            &ctx_archived,
            &state,
            &slug,
            &fixed,
            Some(&report_path),
            Some(b"# Prior findings\n"),
            renamed_subject,
        )
        .unwrap();
        assert_eq!(fallback, renamed_subject);

        // 3. Transient runtime read error -> returns AskError::Failed (never silently splits).
        let broken = registry_with(ReadOutcome::Error("connection refused"));
        let ctx_broken = test_ctx(&home, &config, &env, &broken, &project, &verdicts, now);
        let err = resolve_rereview_subject(
            &ctx_broken,
            &state,
            &slug,
            &fixed,
            Some(&report_path),
            Some(b"# Prior findings\n"),
            renamed_subject,
        )
        .unwrap_err();
        assert!(matches!(err, AskError::Failed(_)));

        // 4. Digest mismatch falls back to canonical report path in logged runner.review_requested events.
        let log = DbEventLog::new(state.clone(), now);
        log.log(&Event::ReviewRequested {
            project: slug.clone(),
            kind: RequestedReviewKind::Review,
            worktree: dir.path().display().to_string(),
            branch: "feature-old".into(),
            head: earlier,
            base,
            report: report_path.display().to_string(),
            prior_report: None,
            prior_report_digest: None,
            disposition: None,
            disposition_digest: None,
            challenged_version: None,
            routing_subject: None,
            sources: Vec::new(),
            asker: None,
        })
        .unwrap();
        let routed_by_path = resolve_rereview_subject(
            &ctx_live,
            &state,
            &slug,
            &fixed,
            Some(&report_path),
            Some(b"# Edited prior text\n"),
            renamed_subject,
        )
        .unwrap();
        assert_eq!(routed_by_path, original_subject);
    }
}
