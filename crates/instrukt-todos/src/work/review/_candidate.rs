//! The candidate's coverage finding (`project/instrukt/spec/feature/workflow/integration-gate`,
//! Review coverage of a candidate): the evidence work holds that
//! workflow's coverage derivation reads, and what work does with its
//! answer — the derived approval recorded and published, or withdrawn.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::config::Configuration;
use instrukt_core::git;
use instrukt_core::ids::CommitSha;
use instrukt_runner::events::{GateHoldCause, HeldGateFact};
use instrukt_runner::state::RunnerState;
use jiff::Timestamp;

use super::{
    _coreview_store, _recognition, _store, Derived, Moment, REMOTE, ReviewError, ReviewWork,
    Verdict, approving, derived_approval, derived_target, evidence, refused,
};
use crate::evidence::{BuildVerdict, ContentDigest, StampFact, TodoStatus};

/// The evidence candidate coverage reads, as work holds it.
struct CoverageReader<'a> {
    work: &'a ReviewWork,
    project: &'a instrukt_runner::interfaces::ProjectRef,
}

impl CoverageReader<'_> {
    /// The todo a commit's `Todo:` trailer names.
    fn todo_of(&self, commit: &CommitSha) -> Result<Option<crate::evidence::TodoEvidence>, String> {
        let Some(records) = &self.work.records else {
            return Ok(None);
        };
        let named = git::run(
            &self.project.root,
            [
                "log",
                "-1",
                "--format=%(trailers:key=Todo,valueonly)",
                commit.as_str(),
            ],
        )
        .map_err(|e| e.to_string())?;
        let Some(slug) = named
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .and_then(|slug| instrukt_core::ids::TodoSlug::parse(slug).ok())
        else {
            return Ok(None);
        };
        records
            .evidence(self.project, &slug)
            .map_err(|e| e.to_string())
    }
}

/// An independent approval a todo's record binds to an exact head.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordApproval {
    head: CommitSha,
    report: String,
    /// For a build-review approval, its stamp's record order: how the
    /// todo's reflection names the verdicts reviewed on its pull request.
    /// None for a reviewed preparation head.
    build: Option<u64>,
}

impl RecordApproval {
    /// The pull request this approval cites: for a build-review approval,
    /// the todo's pull request once `reflected` — the pull request and the
    /// build verdicts reviewed there — holds its own verdict, whatever
    /// became of any other; never for a reviewed preparation head.
    fn cited_pull(&self, reflected: Option<&(u64, Vec<u64>)>) -> Option<u64> {
        match (self.build, reflected) {
            (Some(sequence), Some((pull, reviews))) if reviews.contains(&sequence) => Some(*pull),
            _ => None,
        }
    }

    /// The covering item's reference (`github-apps`, Verdict publication):
    /// the todo, the approval and its report's digest, and the pull request
    /// it cites.
    fn reference(
        &self,
        todo: &instrukt_core::ids::TodoSlug,
        reflected: Option<&(u64, Vec<u64>)>,
    ) -> String {
        let (head, report) = (&self.head, &self.report);
        match (self.build, self.cited_pull(reflected)) {
            (Some(_), Some(pull)) => format!(
                "build-review approval of {head} in todo {todo} ({report}), reflected as a review on pull request #{pull}"
            ),
            (Some(_), None) => format!("build-review approval of {head} in todo {todo} ({report})"),
            (None, _) => format!("preparation-head approval of {head} in todo {todo} ({report})"),
        }
    }
}

/// The head a todo's record approves last, when the last build verdict or
/// preparation-head review of that head among `facts` approves it.
fn record_approval<'a>(
    stamps: impl IntoIterator<Item = (u64, &'a crate::evidence::StampFact)>,
    commit: Option<&CommitSha>,
) -> Option<RecordApproval> {
    use crate::evidence::{BuildVerdict, ReviewVerdict, StampFact};
    let mut last: Option<(RecordApproval, bool)> = None;
    for (sequence, fact) in stamps {
        let (head, report, approves, build) = match fact {
            StampFact::BuildVerdict {
                verdict,
                target,
                report,
            } => (
                target,
                report,
                *verdict == BuildVerdict::Approve,
                Some(sequence),
            ),
            StampFact::PreparationHeadReviewed {
                verdict,
                head,
                report,
            } => (head, report, *verdict == ReviewVerdict::Approve, None),
            _ => continue,
        };
        if commit.is_none_or(|commit| commit == head) {
            last = Some((
                RecordApproval {
                    head: head.clone(),
                    report: report.to_string(),
                    build,
                },
                approves,
            ));
        }
    }
    last.filter(|(_, approves)| *approves)
        .map(|(approval, _)| approval)
}

impl CoverageReader<'_> {
    /// The todo's pull request with the build verdicts reviewed there, by
    /// their stamps' record order, when it has one.
    fn reflection(&self, todo: &crate::work::TodoId) -> Result<Option<(u64, Vec<u64>)>, String> {
        use instrukt_core::state_db::rusqlite::OptionalExtension as _;
        let Some(db) = instrukt_core::state_db::StateRead::open(&self.work.home)
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        db.conn()
            .query_row(
                "SELECT pull_number, reviews FROM reflections
                 WHERE todo_id = ?1 AND pull_number IS NOT NULL",
                [todo.as_str()],
                |row| Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?
            .map(|(pull, reviews)| {
                serde_json::from_str::<Vec<u64>>(&reviews)
                    .map(|reviews| (pull, reviews))
                    .map_err(|error| error.to_string())
            })
            .transpose()
    }
}

impl crate::workflow::CoverageEvidence for CoverageReader<'_> {
    fn approved(&self, commit: &CommitSha) -> Result<Option<crate::workflow::Approved>, String> {
        let held =
            evidence(&self.work.home, &self.project.slug, commit).map_err(|e| e.to_string())?;
        if let Some(version) = approving(&held) {
            return Ok(Some(crate::workflow::Approved {
                reference: format!(
                    "head verdict {} of {commit} by {}",
                    version.name, version.reviewer
                ),
                todo: None,
            }));
        }
        let Some(record) = self.todo_of(commit)? else {
            return Ok(None);
        };
        let Some(approval) = record_approval(
            record.stamps.iter().map(|s| (s.sequence, &s.fact)),
            Some(commit),
        ) else {
            return Ok(None);
        };
        let reflected = match approval.build {
            Some(_) => self.reflection(&record.id)?,
            None => None,
        };
        Ok(Some(crate::workflow::Approved {
            reference: approval.reference(&record.slug, reflected.as_ref()),
            todo: Some(record.slug.clone()),
        }))
    }

    fn exempted(&self, commit: &CommitSha) -> Result<Option<String>, String> {
        let held =
            evidence(&self.work.home, &self.project.slug, commit).map_err(|e| e.to_string())?;
        Ok(held.exemption.map(|exemption| {
            format!(
                "exemption of {commit}: {} (declared by {})",
                exemption.basis,
                exemption
                    .declared_by
                    .map_or_else(|| "no resolved session".to_owned(), |s| s.to_string())
            )
        }))
    }

    fn delivery_head(
        &self,
        todo: &instrukt_core::ids::TodoSlug,
    ) -> Result<Option<CommitSha>, String> {
        let Some(records) = &self.work.records else {
            return Ok(None);
        };
        Ok(records
            .evidence(self.project, todo)
            .map_err(|e| e.to_string())?
            .and_then(|record| {
                record_approval(record.stamps.iter().map(|s| (s.sequence, &s.fact)), None)
            })
            .map(|approval| approval.head))
    }

    fn sessions(&self, commit: &CommitSha) -> Result<Vec<String>, String> {
        super::project(self.project.slug.clone(), &self.project.root)
            .sessions_of(&self.work.home, commit)
            .map_err(|e| e.to_string())
    }

    fn red_promotion(&self, head: &CommitSha) -> Result<Option<CommitSha>, String> {
        let state = RunnerState::new(&self.work.home);
        if !instrukt_runner::review::observed_red(&state, &self.project.slug, head)
            .map_err(|e| e.to_string())?
        {
            return Ok(None);
        }
        let held =
            evidence(&self.work.home, &self.project.slug, head).map_err(|e| e.to_string())?;
        if let Some(version) = held.current() {
            return Ok(Some(version.base.clone()));
        }
        let derived = derived_approval(&self.work.home, &self.project.slug, head)
            .map_err(|e| e.to_string())?;
        Ok(derived.and_then(|d| CommitSha::parse(&d.canonical).ok()))
    }
}

/// Local-only reader for [`crate::workflow::gate_holds`]: reads `state/instrukt.db`
/// and git with zero network I/O.
struct GateHoldReader<'a> {
    work: &'a ReviewWork,
    project: &'a instrukt_runner::interfaces::ProjectRef,
    owner_approval_required: bool,
    /// Per-commit ordered `(verdict, at_ms, independent)` from non-removed todos
    /// of this project, loaded once per derivation.
    todo_verdicts: BTreeMap<CommitSha, Vec<(BuildVerdict, i64, bool)>>,
}

impl<'a> GateHoldReader<'a> {
    fn open(
        work: &'a ReviewWork,
        project: &'a instrukt_runner::interfaces::ProjectRef,
        owner_approval_required: bool,
    ) -> Result<Self, String> {
        let mut todo_verdicts: BTreeMap<CommitSha, Vec<(BuildVerdict, i64, bool)>> =
            BTreeMap::new();
        let store = crate::work::_store::Store::new(&work.home, &project.slug);
        let items = store.items().map_err(|error| error.to_string())?;
        for item in items {
            if item.record.status == TodoStatus::Removed {
                continue;
            }
            let claim_holder = item
                .record
                .claim
                .as_ref()
                .and_then(|c| c.session.clone())
                .map(crate::evidence::Actor::Session);
            for stamp in &item.record.stamps {
                if let StampFact::BuildVerdict {
                    verdict, target, ..
                } = &stamp.fact
                {
                    let independent = claim_holder
                        .as_ref()
                        .is_none_or(|holder| holder != &stamp.actor);
                    todo_verdicts.entry(target.clone()).or_default().push((
                        *verdict,
                        stamp.at.as_millisecond(),
                        independent,
                    ));
                }
            }
        }
        Ok(Self {
            work,
            project,
            owner_approval_required,
            todo_verdicts,
        })
    }
}

impl crate::workflow::GateHoldEvidence for GateHoldReader<'_> {
    fn owner_gated_pulls(&self) -> Result<Vec<crate::workflow::OwnerGatedPull>, String> {
        let Some(conn) = _store::reader(&self.work.home).map_err(|error| error.to_string())? else {
            return Ok(Vec::new());
        };
        let gates = _coreview_store::load_gates(&conn, &self.project.slug)
            .map_err(|error| error.to_string())?;
        let heads = _coreview_store::load_pull_heads(&conn, &self.project.slug)
            .map_err(|error| error.to_string())?;
        let approvals = _coreview_store::load_owner_approvals(&conn, &self.project.slug)
            .map_err(|error| error.to_string())?;

        let mut gated_pulls: BTreeSet<u64> = gates.iter().map(|g| g.pull_request).collect();
        if self.owner_approval_required {
            gated_pulls.extend(heads.iter().map(|h| h.pull_request));
        }
        if gated_pulls.is_empty() {
            return Ok(Vec::new());
        }

        let mut heads_by_pr: BTreeMap<u64, BTreeSet<CommitSha>> = BTreeMap::new();
        for head in heads {
            if gated_pulls.contains(&head.pull_request) {
                heads_by_pr
                    .entry(head.pull_request)
                    .or_default()
                    .insert(head.head_commit);
            }
        }
        for gate in gates {
            heads_by_pr
                .entry(gate.pull_request)
                .or_default()
                .insert(gate.head_commit);
        }

        let mut approved_by_pr: BTreeMap<u64, Vec<CommitSha>> = BTreeMap::new();
        for approval in approvals {
            if gated_pulls.contains(&approval.pull_request) {
                approved_by_pr
                    .entry(approval.pull_request)
                    .or_default()
                    .push(approval.head_commit);
            }
        }

        Ok(gated_pulls
            .into_iter()
            .filter_map(|pull_request| {
                let heads: Vec<CommitSha> = heads_by_pr
                    .remove(&pull_request)
                    .map(|set| set.into_iter().collect())
                    .unwrap_or_default();
                if heads.is_empty() {
                    return None;
                }
                let approved_heads = approved_by_pr.remove(&pull_request).unwrap_or_default();
                Some(crate::workflow::OwnerGatedPull {
                    pull_request,
                    heads,
                    approved_heads,
                })
            })
            .collect())
    }

    fn revised_change_request_ms(&self, commit: &CommitSha) -> Result<Option<i64>, String> {
        let mut revised_ms: Option<i64> = None;
        let held = evidence(&self.work.home, &self.project.slug, commit)
            .map_err(|error| error.to_string())?;
        let had_todo_verdict = self
            .todo_verdicts
            .get(commit)
            .is_some_and(|list| !list.is_empty());
        if let Some(version) = held.current()
            && version.verdict == Verdict::NeedsWork
            && (version.number > 1 || had_todo_verdict)
        {
            revised_ms = Some(version.moment.as_millisecond());
        }
        if let Some(stamps) = self.todo_verdicts.get(commit)
            && stamps.len() >= 2
            && let Some((BuildVerdict::ChangesRequested, at_ms, _)) = stamps.last()
        {
            revised_ms = Some(revised_ms.map_or(*at_ms, |prev| prev.max(*at_ms)));
        }
        Ok(revised_ms)
    }

    fn approved_ms(&self, commit: &CommitSha) -> Result<Option<i64>, String> {
        let mut best: Option<i64> = None;
        let held = evidence(&self.work.home, &self.project.slug, commit)
            .map_err(|error| error.to_string())?;
        if let Some(version) = approving(&held) {
            best = Some(version.moment.as_millisecond());
        }
        if let Some(stamps) = self.todo_verdicts.get(commit)
            && let Some((BuildVerdict::Approve, at_ms, true)) = stamps.last()
        {
            best = Some(best.map_or(*at_ms, |prev| prev.max(*at_ms)));
        }
        Ok(best)
    }
}

/// Local-only candidate gate-hold evaluation (`integration-gate`, A revised or
/// owner-gated head), zero network I/O.
pub(super) fn candidate_gate_holds(
    work: &ReviewWork,
    project: &instrukt_runner::interfaces::ProjectRef,
    candidate: &CommitSha,
    owner_approval_required: bool,
) -> Result<Vec<HeldGateFact>, String> {
    let canonical_branch =
        git::default_branch(&project.root, REMOTE).map_err(|error| error.to_string())?;
    let canonical = format!("refs/remotes/{REMOTE}/{canonical_branch}");
    let reader = GateHoldReader::open(work, project, owner_approval_required)?;
    crate::workflow::gate_holds(&project.root, candidate, &canonical, &reader)
}

/// Single-owner precedence rule for candidate gate-hold statuses: a revised
/// change request supersedes an owner gate hold.
pub(super) fn primary_gate_hold_cause(
    holds: &[instrukt_runner::events::HeldGateFact],
) -> Option<GateHoldCause> {
    if holds.is_empty() {
        return None;
    }
    if holds
        .iter()
        .any(|h| h.cause == GateHoldCause::RevisedChangesRequested)
    {
        Some(GateHoldCause::RevisedChangesRequested)
    } else {
        Some(GateHoldCause::OwnerGate)
    }
}

struct DerivedDelivery<'a> {
    work: &'a ReviewWork,
    project: &'a instrukt_runner::interfaces::ProjectRef,
    repository: &'a str,
    head: &'a CommitSha,
    canonical: &'a str,
    items: &'a [crate::workflow::CoveringItem],
    pulls: &'a [u64],
    trigger: &'a instrukt_runner::interfaces::PublishTrigger,
    now: Timestamp,
    clock: &'a dyn Fn() -> Timestamp,
}

/// Persists `Derived` in `review_derived_approvals` and delivers commit status
/// (`instrukt/review` = `success`) and PR review on `pulls`.
fn record_and_deliver_derived(delivery: DerivedDelivery<'_>) -> Result<(), ReviewError> {
    let based = git::run(
        &delivery.project.root,
        ["merge-base", delivery.head.as_str(), delivery.canonical],
    )?;
    let coverage = serde_json::to_string_pretty(&serde_json::json!({
        "candidate": delivery.head.as_str(),
        "canonical": based.trim(),
        "covering": delivery.items.iter().map(|item| serde_json::json!({
            "commit": item.commit.as_str(),
            "kind": item.kind.as_str(),
            "evidence": item.reference,
        })).collect::<Vec<_>>(),
    }))
    .map_err(|e| ReviewError::Record(e.to_string()))?;
    let approval = Derived {
        candidate: delivery.head.clone(),
        canonical: based.trim().to_owned(),
        name: ContentDigest::of(&coverage),
        coverage,
        moment: Moment::decided(delivery.now, None),
        recorded_at: delivery.now,
        withdrawn: None,
        imported: false,
    };
    let mut db = _store::open(&delivery.work.home)?;
    db.write(|tx| _store::record_derived(tx, &delivery.project.slug, &approval))?;
    drop(db);
    tracing::info!(
        event = "review_derived_approval_recorded",
        project = %delivery.project.slug,
        candidate = %delivery.head,
        items = delivery.items.len()
    );
    let reviewer = delivery
        .work
        .access
        .review_identities()
        .map_err(|error| refused(error.to_string()))?
        .reviewer;
    _recognition::Publication::new(_recognition::PublicationContext {
        home: &delivery.work.home,
        access: &delivery.work.access,
        project: &delivery.project.slug,
        repository: delivery.repository,
        reviewer: &reviewer,
        now: delivery.now,
        clock: delivery.clock,
    })?
    .deliver(
        delivery.head,
        &derived_target(&approval),
        delivery.pulls,
        delivery.trigger,
    )?;
    Ok(())
}

/// Work's part of a candidate's coverage (`integration-gate`, Review
/// coverage of a candidate): gate holds are checked locally before any
/// settled verdict or derived approval short-circuit; otherwise the
/// candidate's own verdict settles it, or workflow derives coverage, and the
/// derived approval is recorded and published, or withdrawn while GitHub does
/// not show it and the candidate held with workflow's decision on it.
pub(super) fn candidate_finding(
    work: &ReviewWork,
    query: &instrukt_runner::interfaces::CandidateQuery<'_>,
    now: Timestamp,
    clock: &dyn Fn() -> Timestamp,
) -> Result<instrukt_runner::interfaces::CandidateFinding, ReviewError> {
    use instrukt_runner::interfaces::CandidateFinding;
    let (project, repository, candidate, pulls) = (
        query.project,
        query.repository,
        query.candidate,
        query.pulls,
    );
    let recorded = derived_approval(&work.home, &project.slug, candidate)?;
    let owner_approval_required = match Configuration::load(&work.home, Some(&project.root))
        .and_then(|cfg| cfg.review_owner_approval())
    {
        Ok(value) => value,
        Err(error) => return Ok(CandidateFinding::CannotAnswer(error.to_string())),
    };
    match candidate_gate_holds(work, project, candidate, owner_approval_required) {
        Err(cause) => return Ok(CandidateFinding::CannotAnswer(cause)),
        Ok(holds) if !holds.is_empty() => {
            if let Some(approval) = recorded.as_ref().filter(|a| a.withdrawn.is_none())
                && let Some(first) = holds.first()
            {
                let mut db = _store::open(&work.home)?;
                db.write(|tx| _store::withdraw(tx, &project.slug, approval, &first.commit, now))?;
                tracing::info!(
                    event = "review_derived_approval_withdrawn_for_gate_hold",
                    project = %project.slug,
                    candidate = %candidate,
                    held_commit = %first.commit,
                    cause = first.cause.as_str()
                );
            }
            if let Some(cause) = primary_gate_hold_cause(&holds) {
                match work.access.review_identities() {
                    Ok(identities) => {
                        match _recognition::Publication::new(_recognition::PublicationContext {
                            home: &work.home,
                            access: &work.access,
                            project: &project.slug,
                            repository,
                            reviewer: &identities.reviewer,
                            now,
                            clock,
                        }) {
                            Ok(publication) => {
                                if let Err(error) = publication.publish_gate_hold_status(
                                    candidate,
                                    cause,
                                    query.trigger,
                                ) {
                                    tracing::warn!(
                                        event = "review_gate_hold_status_failed",
                                        project = %project.slug,
                                        candidate = %candidate,
                                        cause = cause.as_str(),
                                        error = %error
                                    );
                                }
                            }
                            Err(error) => {
                                tracing::warn!(
                                    event = "review_gate_hold_status_failed",
                                    project = %project.slug,
                                    candidate = %candidate,
                                    cause = cause.as_str(),
                                    error = %error
                                );
                            }
                        }
                    }
                    Err(error) => {
                        tracing::warn!(
                            event = "review_gate_hold_status_client_unavailable",
                            project = %project.slug,
                            candidate = %candidate,
                            cause = cause.as_str(),
                            stage = "review_identities",
                            error = %error
                        );
                    }
                }
            }
            return Ok(CandidateFinding::HeldByGate(holds));
        }
        Ok(_) => {}
    }
    let held = evidence(&work.home, &project.slug, candidate)?;
    if held
        .current()
        .is_some_and(|version| version.base_on_canonical)
    {
        return Ok(CandidateFinding::Settled);
    }
    if let Some(approval) = recorded.as_ref().filter(|a| a.withdrawn.is_none()) {
        let reviewer = match work.access.review_identities() {
            Ok(identities) => identities.reviewer,
            Err(error) => return Ok(CandidateFinding::CannotAnswer(error.to_string())),
        };
        let publication = _recognition::Publication::new(_recognition::PublicationContext {
            home: &work.home,
            access: &work.access,
            project: &project.slug,
            repository,
            reviewer: &reviewer,
            now,
            clock,
        })?;
        match publication.status_shows(candidate, &derived_target(approval), query.trigger, true) {
            Ok(true) => return Ok(CandidateFinding::Settled),
            Ok(false) => {}
            Err(error) => return Ok(CandidateFinding::CannotAnswer(error.to_string())),
        }
    }
    let canonical_branch = git::default_branch(&project.root, REMOTE)?;
    let canonical = format!("refs/remotes/{REMOTE}/{canonical_branch}");
    let reader = CoverageReader { work, project };
    match crate::workflow::coverage(&project.root, candidate, &canonical, &reader) {
        crate::workflow::Coverage::CannotAnswer(cause) => Ok(CandidateFinding::CannotAnswer(cause)),
        crate::workflow::Coverage::Uncovered(found) => {
            if let Some(approval) = recorded.as_ref().filter(|a| a.withdrawn.is_none())
                && let Some(first) = found.first()
            {
                let commit = &first.commit;
                let mut db = _store::open(&work.home)?;
                db.write(|tx| _store::withdraw(tx, &project.slug, approval, commit, now))?;
                tracing::info!(event = "review_derived_approval_withdrawn", project = %project.slug, candidate = %candidate, uncovered = %commit);
            }
            Ok(CandidateFinding::Held(crate::workflow::held(
                &found,
                query.presence,
            )))
        }
        crate::workflow::Coverage::Covered(items) => {
            record_and_deliver_derived(DerivedDelivery {
                work,
                project,
                repository,
                head: candidate,
                canonical: &canonical,
                items: &items,
                pulls,
                trigger: query.trigger,
                now,
                clock,
            })?;
            Ok(CandidateFinding::Covered)
        }
    }
}

/// Derives whether an eligible pull-request head `query` names is covered
/// without gate holds, and if so persists its derived approval and delivers
/// `instrukt/review` commit status (`success`) and PR review on `pulls`.
///
/// Uncovered, gate-held, or unanswerable heads return `Ok(false)` without
/// emitting candidate holds or withdrawing anything, falling through to normal
/// pull-request review.
pub(super) fn derive_pull_head(
    work: &ReviewWork,
    query: &instrukt_runner::interfaces::PullHeadQuery<'_>,
    now: Timestamp,
    clock: &dyn Fn() -> Timestamp,
) -> Result<bool, ReviewError> {
    let (project, repository, head, pulls, trigger) = (
        query.project,
        query.repository,
        query.head,
        query.pulls,
        query.trigger,
    );
    let Ok(owner_approval_required) = Configuration::load(&work.home, Some(&project.root))
        .and_then(|cfg| cfg.review_owner_approval())
    else {
        return Ok(false);
    };
    match candidate_gate_holds(work, project, head, owner_approval_required) {
        Ok(holds) if holds.is_empty() => {}
        Ok(_) | Err(_) => return Ok(false),
    }
    let canonical_branch = git::default_branch(&project.root, REMOTE)?;
    let canonical = format!("refs/remotes/{REMOTE}/{canonical_branch}");
    let reader = CoverageReader { work, project };
    match crate::workflow::coverage(&project.root, head, &canonical, &reader) {
        crate::workflow::Coverage::Covered(items) if !items.is_empty() => {
            record_and_deliver_derived(DerivedDelivery {
                work,
                project,
                repository,
                head,
                canonical: &canonical,
                items: &items,
                pulls,
                trigger,
                now,
                clock,
            })?;
            Ok(true)
        }
        crate::workflow::Coverage::Covered(_)
        | crate::workflow::Coverage::Uncovered(_)
        | crate::workflow::Coverage::CannotAnswer(_) => Ok(false),
    }
}

/// Pure local check (zero GitHub calls): whether `candidate` is currently
/// covered by local review evidence and would therefore owe recording and
/// publishing a derived approval.
pub(super) fn candidate_is_locally_covered(
    work: &ReviewWork,
    project: &instrukt_runner::interfaces::ProjectRef,
    candidate: &CommitSha,
) -> Result<bool, ReviewError> {
    let canonical_branch = git::default_branch(&project.root, REMOTE)?;
    let canonical = format!("refs/remotes/{REMOTE}/{canonical_branch}");
    let reader = CoverageReader { work, project };
    Ok(matches!(
        crate::workflow::coverage(&project.root, candidate, &canonical, &reader),
        crate::workflow::Coverage::Covered(ref items) if !items.is_empty()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(c: char) -> CommitSha {
        CommitSha::parse(&c.to_string().repeat(40)).unwrap()
    }

    fn build(verdict: crate::evidence::BuildVerdict, target: char) -> crate::evidence::StampFact {
        crate::evidence::StampFact::BuildVerdict {
            verdict,
            target: sha(target),
            report: ContentDigest::of("report"),
        }
    }

    #[test]
    fn a_finalized_approval_cites_the_todos_pull_request_once_its_own_verdict_is_reflected_there() {
        use crate::evidence::BuildVerdict::{Approve, ChangesRequested};
        let facts = [build(ChangesRequested, 'a'), build(Approve, 'a')];
        let stamps = [(3, &facts[0]), (7, &facts[1])];
        let approval = record_approval(stamps, Some(&sha('a'))).unwrap();
        assert_eq!(approval.build, Some(7));
        assert_eq!(approval.cited_pull(Some(&(12, vec![3, 7]))), Some(12));
        assert_eq!(
            approval.cited_pull(Some(&(12, vec![3]))),
            None,
            "not yet reflected there"
        );
        assert_eq!(approval.cited_pull(None), None);
    }

    #[test]
    fn an_approval_is_cited_when_an_earlier_verdict_is_not_reflected() {
        use crate::evidence::BuildVerdict::{Approve, ChangesRequested};
        let facts = [build(ChangesRequested, 'a'), build(Approve, 'a')];
        let stamps = [(3, &facts[0]), (7, &facts[1])];
        let approval = record_approval(stamps, Some(&sha('a'))).unwrap();
        assert_eq!(approval.cited_pull(Some(&(12, vec![7]))), Some(12));
    }

    #[test]
    fn a_reviewed_preparation_heads_approval_cites_no_pull_request() {
        let facts = [crate::evidence::StampFact::PreparationHeadReviewed {
            verdict: crate::evidence::ReviewVerdict::Approve,
            head: sha('a'),
            report: ContentDigest::of("report"),
        }];
        let approval = record_approval([(1, &facts[0])], Some(&sha('a'))).unwrap();
        assert_eq!(approval.build, None);
        assert_eq!(approval.cited_pull(Some(&(12, vec![1]))), None);
    }
}
