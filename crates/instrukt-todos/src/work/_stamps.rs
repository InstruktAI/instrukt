//! The admitted stamp forms and the evidence each binds (`stamps`,
//! "Mutation boundary" and "Stamp forms"; `approvals`, "Command
//! boundary"). A form resolves against the current record and the
//! caller's worktree into one [`StampFact`], or is refused naming what is
//! missing.

use std::path::Path;

use instrukt_core::git;
use instrukt_core::ids::{CommitSha, SessionRef, TodoSlug};
use instrukt_runner::interfaces::{AssignmentKind, TodoKind};
use jiff::Timestamp;

use super::_error::WorkError;
use super::_model::{Binding, TodoRecord, TodoRef};
use super::Checkouts;
use crate::evidence::{
    Actor, ApprovalGate, ApprovedBy, ArtifactName, BuildVerdict, ContentDigest, DriftClass,
    Grounding, PreparationReview, ReviewVerdict, StampFact, TaskResult, VerificationDisposition,
    artifact_names,
};

/// One admitted stamp form, as `instrukt todo stamp <slug>` takes it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StampRequest {
    /// `--verdict approve|needs_work --phase prd_review|architecture_review|plan_review`.
    PreparationVerdict {
        phase: PreparationReview,
        verdict: ReviewVerdict,
    },
    /// `--verdict approve|changes_requested --phase build_review [--commit <sha>]`.
    BuildVerdict {
        verdict: BuildVerdict,
        commit: Option<CommitSha>,
    },
    /// `--prd-approved|--task-approved --by human [--reason <text>]`: a
    /// human's approval, with the words they gave it in and when they said
    /// them. The stamp names the caller that records it.
    Approval {
        gate: ApprovalGate,
        reasoning: Option<String>,
    },
    /// `--prd-approved|--task-approved --carry-from <stamp-id>`: an earlier
    /// approval carried to the current evidence (`approvals`).
    CarriedApproval { gate: ApprovalGate, from: u64 },
    /// `--intent-checked [--conversation <runtime:id>]`.
    IntentChecked { conversation: Option<SessionRef> },
    /// `--kickback --reason <text>`.
    Kickback { reason: String },
    /// `--architecture-skipped <reason>`.
    ArchitectureSkipped { reason: String },
    /// `--diagnosis-unresolved --reason <text>`.
    DiagnosisUnresolved { reason: String },
    /// `--drift-reviewed <artifact> cosmetic|substantive <reason>`.
    DriftReviewed {
        artifact: ArtifactName,
        class: DriftClass,
        reason: String,
    },
    /// `--build-started`.
    BuildStarted,
    /// `--build-complete`.
    BuildComplete,
    /// Completion and release of the caller's bound attempt, when present.
    RoleComplete,
    /// `--deferrals-processed`.
    DeferralsProcessed,
    /// `--finalize-ready`.
    FinalizeReady,
    /// `--verification <disposition> [--follow-up <slug>]`: a live
    /// verification disposition of the candidate at the clean head
    /// (`stamps`, "Verification dispositions").
    VerificationDisposition {
        disposition: VerificationDisposition,
        follow_up: Option<TodoSlug>,
    },
    /// `--task-firing-started [--occurrence <RFC 3339>]`: the occurrence
    /// the run executes; now when not given (deliberate pickup).
    TaskFiringStarted { occurrence: Option<Timestamp> },
    /// `--task-outcome success|error [--reason <text>] [--occurrence <RFC 3339>]`.
    TaskOutcome {
        result: TaskResult,
        reason: Option<String>,
        occurrence: Option<Timestamp>,
    },
    /// `--irreversible <true|false> --reason <text>`.
    Irreversibility { irreversible: bool, reason: String },
}

/// What resolving a form needs besides the record.
pub(crate) struct StampInputs<'a> {
    /// Where the facts of the caller's checkout come from.
    pub checkouts: Checkouts<'a>,
    /// The caller's working directory: the worktree whose head commit-bound
    /// stamps name.
    pub cwd: &'a Path,
    /// The project repository's root checkout, used to verify explicit
    /// `--commit <sha>` targets independently of the caller's cwd.
    pub project_root: &'a Path,
    /// The project's default branch, from which a build starts.
    pub base_branch: &'a str,
    /// The acting session, when the caller runs in one.
    pub session: Option<&'a SessionRef>,
    pub completion: Option<&'a Binding>,
    /// A head already validated for attempt release or finalize readiness.
    pub workspace_head: Option<&'a CommitSha>,
    /// The open todo a verification disposition's `--follow-up` names, as
    /// the work session resolved it: `None` when none was named, or when
    /// the slug names no todo of the project that is neither delivered nor
    /// withdrawn.
    pub follow_up: Option<&'a TodoRef>,
    /// Validated task-firing start from `work::_tasks::validate_task_run_start`.
    pub task_start: Option<&'a super::_tasks::ValidatedTaskStart>,
}

/// What a stamp form resolved to: the fact, and the effects that come with
/// it on the record.
pub(crate) struct Resolved {
    pub fact: StampFact,
    /// The work branch a build-start stamp records.
    pub branch: Option<String>,
    /// The fact is already recorded (a start the runner stamped for the
    /// caller's run): nothing new is written.
    pub already_recorded: bool,
    /// The outcome ends the execution that holds the claim: the claim is
    /// released (a claim covers one occurrence's run).
    pub releases_claim: bool,
    /// A successful one-off (unscheduled or `at`) task outcome delivers the
    /// task record without a repository commit.
    pub delivers_task: bool,
}

impl StampInputs<'_> {
    fn commit(&self) -> Result<CommitSha, WorkError> {
        self.workspace_head
            .cloned()
            .map_or_else(|| self.checkouts.head(self.checkout()?.as_path()), Ok)
    }

    /// The root of the caller's checkout.
    fn checkout(&self) -> Result<std::path::PathBuf, WorkError> {
        self.checkouts.containing(self.cwd)?.ok_or_else(|| {
            WorkError::refused("this stamp names the head of a checkout; run it inside one")
        })
    }

    /// The caller's work branch.
    fn work_branch(&self) -> Result<String, WorkError> {
        let branch = self.checkouts.branch(&self.checkout()?)?;
        if branch.is_empty() {
            return Err(WorkError::refused(
                "a build starts on a work branch; HEAD is detached",
            ));
        }
        Ok(branch)
    }
}

pub(crate) fn resolve(
    request: &StampRequest,
    record: &TodoRecord,
    inputs: &StampInputs<'_>,
) -> Result<Resolved, WorkError> {
    let plain = |fact| Resolved {
        fact,
        branch: None,
        already_recorded: false,
        releases_claim: false,
        delivers_task: false,
    };
    Ok(match request {
        StampRequest::PreparationVerdict { phase, verdict } => {
            let (target, report) = reviewed_artifacts(record.kind, *phase);
            plain(StampFact::PreparationVerdict {
                phase: *phase,
                verdict: *verdict,
                target: current(record, target)?,
                report: current(record, report)?,
            })
        }
        StampRequest::BuildVerdict { verdict, commit } => {
            let target = match commit {
                Some(sha) => {
                    let object = format!("{sha}^{{commit}}");
                    if !git::succeeds(
                        inputs.project_root,
                        ["rev-parse", "--verify", "--quiet", object.as_str()],
                    )? {
                        return Err(WorkError::refused(format!(
                            "`{sha}` is not a commit in this project's repository"
                        )));
                    }
                    sha.clone()
                }
                None => inputs.commit()?,
            };
            plain(StampFact::BuildVerdict {
                verdict: *verdict,
                target,
                report: current(record, artifact_names::REVIEW_FINDINGS)?,
            })
        }
        StampRequest::Approval { gate, reasoning } => {
            let target = approval_target(record, *gate)?;
            if *gate == ApprovalGate::Prd {
                require_prd_review_for_approval(record, &target)?;
            }
            Resolved {
                fact: StampFact::Approval {
                    gate: *gate,
                    by: ApprovedBy::Human,
                    target,
                    carried_from: None,
                    carried_stamp: None,
                    reasoning: reasoning.clone(),
                    decision_words: None,
                    source_comment_url: None,
                    writers: None,
                    source_action: None,
                },
                branch: None,
                already_recorded: false,
                releases_claim: false,
                delivers_task: false,
            }
        }
        StampRequest::CarriedApproval { gate, from } => {
            if *gate == ApprovalGate::Irreversibility {
                return Err(WorkError::refused(
                    "an irreversibility sign-off is never carried; a human signs off the current preparation directly",
                ));
            }
            let target = approval_target(record, *gate)?;
            let earlier = record
                .stamps
                .iter()
                .find(|s| s.sequence == *from)
                .ok_or_else(|| {
                    WorkError::refused(format!(
                        "this todo has no stamp #{from}; `instrukt todo show` numbers its stamps"
                    ))
                })?;
            let StampFact::Approval {
                gate: earlier_gate,
                by,
                target: earlier_target,
                carried_from: original_target,
                carried_stamp: original,
                ..
            } = &earlier.fact
            else {
                return Err(WorkError::refused(format!(
                    "stamp #{from} is no approval; a carry carries an earlier approval"
                )));
            };
            if earlier_gate != gate {
                return Err(WorkError::refused(format!(
                    "stamp #{from} approves another gate"
                )));
            }
            // Only a human's approval is carried: a peer approval recorded
            // earlier is history and satisfies no gate.
            if *by != ApprovedBy::Human {
                return Err(WorkError::refused(format!(
                    "stamp #{from} is an earlier peer approval, which satisfies no gate and is not carried; a human approves the current evidence with `--by human`"
                )));
            }
            // Carry is accepted only under an independent review's approval
            // of the new evidence that still stands.
            let review_check = match gate {
                ApprovalGate::Prd => {
                    let evidence = super::_ports::to_evidence(record.clone(), Vec::new());
                    crate::workflow::current_prd_review(&evidence).map(|_| ())
                }
                ApprovalGate::Task => {
                    supporting_review(record, PreparationReview::PlanReview, &target)
                }
                ApprovalGate::Irreversibility => {
                    unreachable!("irreversibility sign-off is never carried")
                }
            };
            if let Err(why) = review_check {
                return Err(WorkError::refused(format!(
                    "carrying an approval needs a standing `{}` verdict `approve` of the current {} ({target}): {why}",
                    match review_of(*gate) {
                        PreparationReview::PrdReview => "prd_review",
                        PreparationReview::ArchitectureReview => "architecture_review",
                        PreparationReview::PlanReview => "plan_review",
                    },
                    match gate {
                        ApprovalGate::Prd => artifact_names::PRD,
                        ApprovalGate::Task => artifact_names::TASK_PLAN,
                        ApprovalGate::Irreversibility =>
                            unreachable!("irreversibility sign-off is never carried"),
                    }
                )));
            }
            // The number and the digest name one approval: the original when
            // the carried approval records it, else the carried stamp itself.
            let (carried_stamp, carried_from) = match (original, original_target) {
                (Some(stamp), Some(digest)) => (*stamp, digest),
                _ => (earlier.sequence, earlier_target),
            };
            Resolved {
                fact: StampFact::Approval {
                    gate: *gate,
                    by: ApprovedBy::Human,
                    target,
                    carried_from: Some(carried_from.clone()),
                    carried_stamp: Some(carried_stamp),
                    reasoning: None,
                    decision_words: None,
                    source_comment_url: None,
                    writers: None,
                    source_action: None,
                },
                branch: None,
                already_recorded: false,
                releases_claim: false,
                delivers_task: false,
            }
        }
        StampRequest::IntentChecked { conversation } => plain(StampFact::IntentChecked {
            input: current(record, artifact_names::INPUT)?,
            conversation: conversation.clone(),
        }),
        StampRequest::Kickback { reason } => plain(StampFact::Kickback {
            reason: required(reason, "--reason")?,
            input: current(record, artifact_names::INPUT)?,
            invalidated_plan: record.current_digest(plan_artifact(record.kind)).cloned(),
            invalidated_reviews: crate::evidence::plan_review_only(),
        }),
        StampRequest::ArchitectureSkipped { reason } => plain(StampFact::ArchitectureSkipped {
            reason: required(reason, "the skip reason")?,
        }),
        StampRequest::DiagnosisUnresolved { reason } => plain(StampFact::DiagnosisUnresolved {
            diagnosis: current(record, artifact_names::DIAGNOSIS)?,
            reason: required(reason, "--reason")?,
        }),
        StampRequest::DriftReviewed {
            artifact,
            class,
            reason,
        } => plain(StampFact::DriftReviewed {
            artifact: artifact.clone(),
            class: *class,
            reason: required(reason, "the drift reason")?,
            examined: current(record, artifact.as_str())?,
            // Captured by the caller, which reads the project's grounding.
            grounding: Grounding::default(),
        }),
        StampRequest::BuildStarted => {
            if record.kind == TodoKind::Task {
                return Err(WorkError::refused(
                    "`--build-started` applies to repository todos; tasks use `--task-firing-started`",
                ));
            }
            let plan = record
                .current_digest(artifact_names::IMPLEMENTATION_PLAN)
                .cloned();
            // Recovery preserves the original base.
            let original = record.stamps.iter().find_map(|s| match &s.fact {
                StampFact::BuildStarted { base, .. } => Some(base.clone()),
                _ => None,
            });
            let base = match original {
                Some(base) => base,
                None => match record
                    .bindings
                    .iter()
                    .find_map(|b| b.worktree.as_ref().and(b.attempt.base_head.clone()))
                {
                    Some(base) => base,
                    None => merge_base(inputs.project_root, &inputs.commit()?, inputs.base_branch)?,
                },
            };
            Resolved {
                fact: StampFact::BuildStarted { base, plan },
                branch: record.branch.clone().or(Some(inputs.work_branch()?)),
                already_recorded: false,
                releases_claim: false,
                delivers_task: false,
            }
        }
        StampRequest::RoleComplete => {
            let binding = inputs.completion;
            let head = inputs.workspace_head;
            let base = binding.and_then(|binding| binding.attempt.base_head.as_ref());
            let commits = if let (Some(base), Some(head)) = (base, head) {
                git::run(
                    inputs.project_root,
                    ["log", "--format=%H", &format!("{base}..{head}")],
                )?
                .lines()
                .map(|sha| CommitSha::parse(sha).map_err(|err| WorkError::refused(err.to_string())))
                .collect::<Result<Vec<_>, _>>()?
            } else {
                Vec::new()
            };
            plain(StampFact::RoleComplete {
                head: head.cloned(),
                role: binding.map(|binding| binding.role.clone()),
                attempt: binding.map(|binding| binding.attempt.number),
                base: base.cloned(),
                artifacts: Vec::new(),
                commits,
            })
        }
        StampRequest::BuildComplete => Resolved {
            branch: if record.branch.is_none() {
                inputs
                    .completion
                    .and_then(|binding| binding.attempt.branch.clone())
            } else {
                None
            },
            ..plain(StampFact::BuildComplete {
                head: inputs.commit()?,
            })
        },
        StampRequest::DeferralsProcessed => plain(StampFact::DeferralsProcessed {
            deferrals: current(record, artifact_names::DEFERRALS)?,
        }),
        StampRequest::FinalizeReady => {
            let commit = inputs.commit()?;
            let already_recorded = record
                .stamps
                .iter()
                .rev()
                .find_map(|stamp| match &stamp.fact {
                    StampFact::FinalizeReady { commit: prior } => Some(prior == &commit),
                    StampFact::BuildComplete { .. }
                    | StampFact::Kickback { .. }
                    | StampFact::BuildVerdict {
                        verdict: BuildVerdict::ChangesRequested,
                        ..
                    } => Some(false),
                    _ => None,
                })
                .unwrap_or(false);
            Resolved {
                branch: record.branch.clone().or_else(|| inputs.work_branch().ok()),
                already_recorded,
                ..plain(StampFact::FinalizeReady { commit })
            }
        }
        StampRequest::VerificationDisposition {
            disposition,
            follow_up,
        } => {
            // Mechanical presence and identity checks only: the findings
            // text is never read (`sdlc/policy/no-semantic-validators`).
            let follow_up = follow_up_of(record, *disposition, follow_up.as_ref(), inputs)?;
            plain(StampFact::VerificationDisposition {
                disposition: *disposition,
                commit: inputs.commit()?,
                report: current(record, artifact_names::VERIFICATION_FINDINGS)?,
                follow_up,
            })
        }
        StampRequest::TaskFiringStarted { .. } => {
            let validated = inputs.task_start.ok_or_else(|| {
                WorkError::refused(
                    "recording a task firing start requires the preparing agent session",
                )
            })?;
            Resolved {
                already_recorded: validated.already_recorded,
                ..plain(StampFact::TaskFiringStarted {
                    occurrence: validated.occurrence,
                })
            }
        }
        StampRequest::TaskOutcome {
            result,
            reason,
            occurrence,
        } => {
            task_only(record)?;
            let stale = |why: &str| {
                WorkError::refused(format!(
                    "this outcome is stale or not this session's: {why}; an outcome is recorded by the session running the current occurrence"
                ))
            };
            let Some(caller) = inputs.session else {
                return Err(stale("no agent session is active"));
            };
            let all = firings(record);
            let mine = all
                .iter()
                .rev()
                .find(|f| {
                    f.actor == &Actor::Session(caller.clone())
                        && occurrence.is_none_or(|o| o == f.occurrence)
                })
                .ok_or_else(|| stale("this session started no firing of that occurrence"))?;
            if has_outcome(record, mine.occurrence) {
                return Err(stale("that occurrence already has its outcome"));
            }
            let latest = all
                .last()
                .map(|f| f.occurrence)
                .ok_or_else(|| stale("the task has no firing"))?;
            if mine.occurrence != latest {
                return Err(stale("a later occurrence has started since"));
            }
            if let Some(binding) = record.bindings.iter().rev().find(|b| {
                b.attempt.assignment == AssignmentKind::Task
                    && b.attempt.occurrence == Some(mine.occurrence)
                    && b.attempt.released_at.is_none()
            }) && binding.session.as_ref() != Some(caller)
            {
                return Err(stale(
                    "the outstanding occurrence belongs to another session",
                ));
            }
            // The claim is this execution's: the runner's claim with this
            // session bound for this occurrence, or this session's own.
            let releases_claim = record
                .claim
                .as_ref()
                .is_some_and(|claim| match &claim.session {
                    Some(holder) => holder == caller,
                    None => record.bindings.iter().any(|b| {
                        b.session.as_ref() == Some(caller)
                            && b.attempt.assignment == AssignmentKind::Task
                            && b.attempt.occurrence == Some(mine.occurrence)
                            && b.attempt.released_at.is_none()
                    }),
                });
            let delivers_task = *result == TaskResult::Success
                && !matches!(
                    record.schedule,
                    Some(instrukt_runner::interfaces::TaskSchedule::Cron(_))
                );
            let occurrence = mine.occurrence;
            let reason = reason
                .as_deref()
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(str::to_owned);
            if *result == TaskResult::Error && reason.is_none() {
                return Err(WorkError::refused(
                    "a failed task outcome records its failure evidence with `--reason <text>`",
                ));
            }
            Resolved {
                releases_claim,
                delivers_task,
                ..plain(StampFact::TaskOutcome {
                    occurrence,
                    result: *result,
                    reason,
                })
            }
        }
        StampRequest::Irreversibility {
            irreversible,
            reason,
        } => {
            if record.kind == TodoKind::Task {
                return Err(WorkError::refused(
                    "a task todo is outside irreversibility classification; approve its task plan with `--task-approved`",
                ));
            }
            plain(StampFact::Irreversibility {
                irreversible: *irreversible,
                reason: required(reason, "--reason")?,
            })
        }
    })
}

/// The follow-up a disposition records: a hotfix deferral names another
/// open todo of the project as its tracked follow-up
/// (`sdlc/policy/live-verification`, Exceptions); no other disposition
/// names one.
fn follow_up_of(
    record: &TodoRecord,
    disposition: VerificationDisposition,
    named: Option<&TodoSlug>,
    inputs: &StampInputs<'_>,
) -> Result<Option<TodoRef>, WorkError> {
    let deferral = disposition == VerificationDisposition::HotfixDeferred;
    let Some(slug) = named else {
        if deferral {
            return Err(WorkError::refused(
                "a hotfix deferral names its tracked follow-up todo; record it with `--verification hotfix_deferred --follow-up <slug>`",
            ));
        }
        return Ok(None);
    };
    if !deferral {
        return Err(WorkError::refused(format!(
            "only a hotfix deferral names a follow-up; drop `--follow-up`, or record `--verification hotfix_deferred --follow-up {slug}`"
        )));
    }
    let todo = inputs.follow_up.ok_or_else(|| {
        WorkError::refused(format!(
            "the follow-up `{slug}` is no open todo of this project: it is unknown, delivered or withdrawn; name the open todo that tracks the deferred verification, or file it first"
        ))
    })?;
    if todo.id == record.id {
        return Err(WorkError::refused(format!(
            "a hotfix deferral's follow-up is another todo; `{slug}` is this one: file the todo that tracks the deferred verification and name it"
        )));
    }
    Ok(Some(todo.clone()))
}

/// Enforces that approving the current PRD requires a standing current
/// independent approving `prd_review` verdict (`workflow::current_prd_review`).
pub(super) fn require_prd_review_for_approval(
    record: &TodoRecord,
    target: &ContentDigest,
) -> Result<(), WorkError> {
    let evidence = super::_ports::to_evidence(record.clone(), Vec::new());
    crate::workflow::current_prd_review(&evidence)
        .map(|_| ())
        .map_err(|why| {
            WorkError::refused(format!(
                "approving the PRD requires a current independent `prd_review` verdict `approve` of the current prd ({target}) and `prd-review-findings`: {why}"
            ))
        })
}

/// The evidence gate `gate` approves: the current prd, or a task's plan.
pub(super) fn approval_target(
    record: &TodoRecord,
    gate: ApprovalGate,
) -> Result<ContentDigest, WorkError> {
    match gate {
        ApprovalGate::Prd => current(record, artifact_names::PRD),
        ApprovalGate::Task => {
            if record.kind != TodoKind::Task {
                return Err(WorkError::refused(
                    "only a task carries a task approval; approve a repository change's prd with `--prd-approved`",
                ));
            }
            current(record, artifact_names::TASK_PLAN)
        }
        ApprovalGate::Irreversibility => {
            if record.kind == TodoKind::Task {
                return Err(WorkError::refused(
                    "a task todo is outside the irreversibility sign-off gate; approve its task plan with `--task-approved`",
                ));
            }
            if !crate::evidence::latest_irreversibility(&record.stamps)
                .is_some_and(|(_, irreversible, _)| irreversible)
            {
                return Err(WorkError::refused(
                    "this todo is not currently classified as irreversible",
                ));
            }
            let histories = super::_ops::artifact_histories(record);
            crate::evidence::preparation_digest(&histories).ok_or_else(|| {
                WorkError::refused("this todo has no preparation artifact to sign off")
            })
        }
    }
}

/// The independent review whose verdict binds a gate's evidence.
/// The artifact a preparation review judges and its findings artifact.
fn reviewed_artifacts(kind: TodoKind, phase: PreparationReview) -> (&'static str, &'static str) {
    match phase {
        PreparationReview::PrdReview => (artifact_names::PRD, artifact_names::PRD_REVIEW_FINDINGS),
        PreparationReview::ArchitectureReview => (
            artifact_names::ARCHITECTURE,
            artifact_names::ARCHITECTURE_REVIEW_FINDINGS,
        ),
        PreparationReview::PlanReview => {
            (plan_artifact(kind), artifact_names::PLAN_REVIEW_FINDINGS)
        }
    }
}

/// Whether the latest `phase` verdict is an approval of `target` that still
/// stands: its target is `target`, its report is the current findings,
/// and no later kickback invalidated that review nor a later substantive
/// drift judgment hit the artifact it judged. The reason when not.
pub(super) fn supporting_review(
    record: &TodoRecord,
    phase: PreparationReview,
    target: &ContentDigest,
) -> Result<(), &'static str> {
    let (_, findings) = reviewed_artifacts(record.kind, phase);
    let Some((seq, verdict, reviewed, report)) =
        record.stamps.iter().rev().find_map(|s| match &s.fact {
            StampFact::PreparationVerdict {
                phase: p,
                verdict,
                target,
                report,
            } if *p == phase => Some((s.sequence, *verdict, target, report)),
            _ => None,
        })
    else {
        return Err("no such review is recorded");
    };
    if verdict != ReviewVerdict::Approve {
        return Err("the latest review did not approve");
    }
    if reviewed != target {
        return Err("the latest review judged other evidence");
    }
    if record.current_digest(findings) != Some(report) {
        return Err("its findings have changed since the review");
    }
    if crate::evidence::latest_invalidation_seq(&record.stamps, phase).is_some_and(|inv| inv > seq)
    {
        return Err("a later kickback or substantive drift invalidated the review");
    }
    Ok(())
}

fn review_of(gate: ApprovalGate) -> PreparationReview {
    match gate {
        ApprovalGate::Prd => PreparationReview::PrdReview,
        ApprovalGate::Task => PreparationReview::PlanReview,
        ApprovalGate::Irreversibility => {
            unreachable!("irreversibility sign-off is never carried")
        }
    }
}

/// One recorded task firing: its occurrence and who started it.
pub(super) struct FiringStart<'r> {
    pub(super) occurrence: Timestamp,
    pub(super) actor: &'r Actor,
}

/// The task's firings, oldest first.
pub(super) fn firings(record: &TodoRecord) -> Vec<FiringStart<'_>> {
    record
        .stamps
        .iter()
        .filter_map(|s| match &s.fact {
            StampFact::TaskFiringStarted { occurrence } => Some(FiringStart {
                occurrence: *occurrence,
                actor: &s.actor,
            }),
            _ => None,
        })
        .collect()
}

/// Whether an outcome is recorded for `occurrence`.
pub(super) fn has_outcome(record: &TodoRecord, occurrence: Timestamp) -> bool {
    record.stamps.iter().any(
        |s| matches!(&s.fact, StampFact::TaskOutcome { occurrence: o, .. } if *o == occurrence),
    )
}

/// The plan artifact of a kind: a task's `task_plan`, otherwise the
/// `implementation_plan`.
fn plan_artifact(kind: TodoKind) -> &'static str {
    match kind {
        TodoKind::Task => artifact_names::TASK_PLAN,
        _ => artifact_names::IMPLEMENTATION_PLAN,
    }
}

fn current(record: &TodoRecord, name: &str) -> Result<ContentDigest, WorkError> {
    record
        .current_digest(name)
        .cloned()
        .ok_or_else(|| missing(name))
}

fn missing(name: &str) -> WorkError {
    WorkError::refused(format!(
        "the stamp binds the current `{name}` artifact, which this todo does not have; write it with `instrukt todo artifacts write <slug> {name} <content>`"
    ))
}

fn required(text: &str, what: &str) -> Result<String, WorkError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(WorkError::refused(format!(
            "the stamp records a reason; {what} is blank"
        )));
    }
    Ok(trimmed.to_owned())
}

fn task_only(record: &TodoRecord) -> Result<(), WorkError> {
    if record.kind == TodoKind::Task {
        Ok(())
    } else {
        Err(WorkError::refused(format!(
            "task firings and outcomes are recorded on tasks; `{}` is a {}",
            record.slug, record.kind
        )))
    }
}

fn merge_base(root: &Path, head: &CommitSha, base_branch: &str) -> Result<CommitSha, WorkError> {
    let sha = match git::run(root, ["merge-base", head.as_str(), base_branch]) {
        Ok(sha) => sha,
        Err(git::GitError::Failed { .. }) => {
            return Err(WorkError::refused(format!(
                "cannot find where this work branch left `{base_branch}`; a build starts from the default branch"
            )));
        }
        Err(err) => return Err(err.into()),
    };
    CommitSha::parse(sha.trim()).map_err(|err| WorkError::refused(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::{Artifact, TodoId, Version};

    /// An active change `ship-it` with a `verification-findings` report.
    fn record() -> TodoRecord {
        let mut record: TodoRecord = serde_json::from_value(serde_json::json!({
            "schema": 4, "id": "ab".repeat(16), "project": "demo", "slug": "ship-it",
            "kind": "change", "status": "active", "created": "2026-01-01T00:00:00Z",
            "created_by": {"person": {"name": "dev"}}, "revision": 1,
        }))
        .unwrap();
        record.artifacts.push(Artifact {
            name: ArtifactName::new(artifact_names::VERIFICATION_FINDINGS),
            address: None,
            versions: vec![Version {
                digest: ContentDigest::of("Tier 0: deterministic CLI change."),
                writer: Actor::Person { name: "dev".into() },
                created: Timestamp::from_second(5).unwrap(),
                derived_from: Vec::new(),
                sequence: 1,
                grounding: Grounding::default(),
                remote: None,
                content: None,
            }],
        });
        record
    }

    /// A repository with one commit: the candidate's clean head.
    fn candidate() -> (tempfile::TempDir, CommitSha) {
        let repo = tempfile::tempdir().unwrap();
        let dir = repo.path();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.com"],
            &["config", "commit.gpgsign", "false"],
            &["commit", "-q", "--allow-empty", "-m", "candidate"],
        ] {
            git::run(dir, args.iter().copied()).unwrap();
        }
        let sha = super::super::_attempts::head(dir, "HEAD").unwrap();
        (repo, sha)
    }

    fn todo_ref(id: char, slug: &str) -> TodoRef {
        TodoRef {
            id: TodoId::parse(&id.to_string().repeat(32)).unwrap(),
            slug: TodoSlug::parse(slug).unwrap(),
        }
    }

    fn resolve_disposition(
        record: &TodoRecord,
        cwd: &Path,
        disposition: VerificationDisposition,
        named: Option<&str>,
        found: Option<&TodoRef>,
    ) -> Result<StampFact, WorkError> {
        let request = StampRequest::VerificationDisposition {
            disposition,
            follow_up: named.map(|slug| TodoSlug::parse(slug).unwrap()),
        };
        let inputs = StampInputs {
            checkouts: Checkouts::Here,
            cwd,
            project_root: cwd,
            base_branch: "main",
            session: None,
            follow_up: found,
            completion: None,
            workspace_head: None,
            task_start: None,
        };
        resolve(&request, record, &inputs).map(|resolved| resolved.fact)
    }

    fn refused(result: Result<StampFact, WorkError>) -> bool {
        matches!(result, Err(WorkError::Refused(_)))
    }

    /// The next version of `name`, holding `text`, on `record`.
    fn artifact(record: &mut TodoRecord, name: &str, text: &str, sequence: u64) -> ContentDigest {
        let digest = ContentDigest::of(text);
        let version = Version {
            digest: digest.clone(),
            writer: Actor::Person { name: "dev".into() },
            created: Timestamp::from_second(6).unwrap(),
            derived_from: Vec::new(),
            sequence,
            grounding: Grounding::default(),
            remote: None,
            content: None,
        };
        let name = ArtifactName::new(name);
        match record.artifacts.iter_mut().find(|a| a.name == name) {
            Some(artifact) => artifact.versions.push(version),
            None => record.artifacts.push(Artifact {
                name,
                address: None,
                versions: vec![version],
            }),
        }
        digest
    }

    fn stamp(record: &mut TodoRecord, sequence: u64, fact: StampFact) {
        record.stamps.push(crate::evidence::StampRecord {
            source_comment_key: None,
            fact,
            at: Timestamp::from_second(7).unwrap(),
            actor: Actor::Person { name: "dev".into() },
            model: None,
            eval_fingerprint: None,
            role: None,
            human_involved: None,
            sequence,
            model_provenance: Default::default(),
        });
    }

    #[test]
    fn a_review_whose_findings_changed_since_no_longer_supports_a_carry() {
        let mut record = record();
        let prd = artifact(&mut record, artifact_names::PRD, "The revised PRD.", 2);
        let findings = artifact(
            &mut record,
            artifact_names::PRD_REVIEW_FINDINGS,
            "No findings.",
            3,
        );
        stamp(
            &mut record,
            4,
            StampFact::PreparationVerdict {
                phase: PreparationReview::PrdReview,
                verdict: ReviewVerdict::Approve,
                target: prd.clone(),
                report: findings,
            },
        );
        assert_eq!(
            supporting_review(&record, PreparationReview::PrdReview, &prd),
            Ok(())
        );
        let findings = record.artifacts.last_mut().unwrap();
        let mut revised = findings.versions.last().unwrap().clone();
        revised.digest = ContentDigest::of("Numbering must restart only for ordered lists.");
        revised.sequence = 5;
        findings.versions.push(revised);
        let refusal = supporting_review(&record, PreparationReview::PrdReview, &prd).unwrap_err();
        insta::assert_snapshot!(refusal, @"its findings have changed since the review");
    }

    #[test]
    fn a_human_approval_is_carried_and_an_earlier_peer_approval_is_not() {
        // A revised PRD under a standing review approval: everything a carry
        // needs, so the two carries below differ only in who approved.
        let mut record = record();
        let prd = artifact(&mut record, artifact_names::PRD, "The revised PRD.", 2);
        let findings = artifact(
            &mut record,
            artifact_names::PRD_REVIEW_FINDINGS,
            "No findings.",
            3,
        );
        let earlier = ContentDigest::of("The PRD as first approved.");
        let approval = |by| StampFact::Approval {
            gate: ApprovalGate::Prd,
            by,
            target: earlier.clone(),
            carried_from: None,
            carried_stamp: None,
            reasoning: None,
            decision_words: None,
            source_comment_url: None,
            writers: None,
            source_action: None,
        };
        stamp(&mut record, 4, approval(ApprovedBy::Human));
        stamp(&mut record, 5, approval(ApprovedBy::Peer));
        let reviewed = |record: &mut TodoRecord, sequence, target, report| {
            stamp(
                record,
                sequence,
                StampFact::PreparationVerdict {
                    phase: PreparationReview::PrdReview,
                    verdict: ReviewVerdict::Approve,
                    target,
                    report,
                },
            );
            record.stamps.last_mut().unwrap().actor =
                Actor::Session(SessionRef::parse("cli:prd-reviewer-1").unwrap());
        };
        reviewed(&mut record, 6, prd.clone(), findings);
        let carry = |record: &TodoRecord, from| {
            let request = StampRequest::CarriedApproval {
                gate: ApprovalGate::Prd,
                from,
            };
            let inputs = StampInputs {
                checkouts: Checkouts::Here,
                cwd: Path::new("."),
                project_root: Path::new("."),
                base_branch: "main",
                session: None,
                follow_up: None,
                completion: None,
                workspace_head: None,
                task_start: None,
            };
            resolve(&request, record, &inputs).map(|resolved| resolved.fact)
        };

        let carried = StampFact::Approval {
            gate: ApprovalGate::Prd,
            by: ApprovedBy::Human,
            target: prd,
            carried_from: Some(earlier.clone()),
            carried_stamp: Some(4),
            reasoning: None,
            decision_words: None,
            source_comment_url: None,
            writers: None,
            source_action: None,
        };
        assert_eq!(carry(&record, 4).ok(), Some(carried.clone()));
        assert!(refused(carry(&record, 5)));

        // Carrying that carried approval to a further revision still names the
        // original: its stamp number with the digest that stamp approved.
        stamp(&mut record, 7, carried);
        let prd = artifact(
            &mut record,
            artifact_names::PRD,
            "The PRD revised again.",
            8,
        );
        let findings = artifact(
            &mut record,
            artifact_names::PRD_REVIEW_FINDINGS,
            "No findings on the second revision.",
            9,
        );
        reviewed(&mut record, 10, prd.clone(), findings);
        let again = StampFact::Approval {
            gate: ApprovalGate::Prd,
            by: ApprovedBy::Human,
            target: prd,
            carried_from: Some(earlier),
            carried_stamp: Some(4),
            reasoning: None,
            decision_words: None,
            source_comment_url: None,
            writers: None,
            source_action: None,
        };
        assert_eq!(carry(&record, 7).ok(), Some(again));
    }

    #[test]
    fn a_hotfix_deferral_binds_head_report_and_its_open_follow_up() {
        let (repo, sha) = candidate();
        let record = record();
        let follow_up = todo_ref('c', "verify-live-later");
        let fact = resolve_disposition(
            &record,
            repo.path(),
            VerificationDisposition::HotfixDeferred,
            Some("verify-live-later"),
            Some(&follow_up),
        )
        .unwrap();
        assert_eq!(
            fact,
            StampFact::VerificationDisposition {
                disposition: VerificationDisposition::HotfixDeferred,
                commit: sha,
                report: ContentDigest::of("Tier 0: deterministic CLI change."),
                follow_up: Some(follow_up),
            }
        );
    }

    /// Follow-up checks precede binding the head: no repository is needed
    /// for them to refuse.
    const NOWHERE: &str = "/nonexistent";

    #[test]
    fn a_hotfix_deferral_without_a_follow_up_is_refused() {
        assert!(refused(resolve_disposition(
            &record(),
            Path::new(NOWHERE),
            VerificationDisposition::HotfixDeferred,
            None,
            None,
        )));
    }

    #[test]
    fn a_follow_up_on_a_disposition_other_than_a_hotfix_deferral_is_refused() {
        let other = todo_ref('c', "verify-live-later");
        assert!(refused(resolve_disposition(
            &record(),
            Path::new(NOWHERE),
            VerificationDisposition::Tier0Skip,
            Some("verify-live-later"),
            Some(&other),
        )));
    }

    #[test]
    fn a_follow_up_naming_no_open_todo_is_refused() {
        assert!(refused(resolve_disposition(
            &record(),
            Path::new(NOWHERE),
            VerificationDisposition::HotfixDeferred,
            Some("gone-todo"),
            None,
        )));
    }

    #[test]
    fn a_follow_up_naming_this_todo_is_refused() {
        let this = todo_ref('a', "ship-it");
        let mut record = record();
        record.id = this.id.clone();
        assert!(refused(resolve_disposition(
            &record,
            Path::new(NOWHERE),
            VerificationDisposition::HotfixDeferred,
            Some("ship-it"),
            Some(&this),
        )));
    }

    #[test]
    fn a_disposition_without_a_findings_report_is_refused() {
        let (repo, _) = candidate();
        let mut record = record();
        record.artifacts.clear();
        assert!(refused(resolve_disposition(
            &record,
            repo.path(),
            VerificationDisposition::Pass,
            None,
            None,
        )));
    }

    #[test]
    fn intent_checked_without_conversation_records_no_origin() {
        let mut record = record();
        let digest = ContentDigest::of("Preserve literal intent.");
        record.artifacts.push(Artifact {
            name: ArtifactName::new(artifact_names::INPUT),
            address: None,
            versions: vec![Version {
                digest: digest.clone(),
                writer: Actor::Person { name: "dev".into() },
                created: Timestamp::from_second(5).unwrap(),
                derived_from: Vec::new(),
                sequence: 1,
                grounding: Grounding::default(),
                remote: None,
                content: None,
            }],
        });
        let inputs = StampInputs {
            checkouts: Checkouts::Here,
            cwd: Path::new(NOWHERE),
            project_root: Path::new(NOWHERE),
            base_branch: "main",
            session: None,
            follow_up: None,
            completion: None,
            workspace_head: None,
            task_start: None,
        };
        let resolved = resolve(
            &StampRequest::IntentChecked { conversation: None },
            &record,
            &inputs,
        )
        .unwrap();
        assert_eq!(
            resolved.fact,
            StampFact::IntentChecked {
                input: digest,
                conversation: None,
            }
        );
    }

    #[test]
    fn irreversibility_classification_and_sign_off_resolution_rules() {
        let mut rec = record();
        rec.kind = TodoKind::Change;
        rec.artifacts.push(Artifact {
            name: ArtifactName::new(artifact_names::INPUT),
            address: None,
            versions: vec![Version {
                digest: ContentDigest::of("Change intent."),
                writer: Actor::Person { name: "dev".into() },
                created: Timestamp::from_second(5).unwrap(),
                derived_from: Vec::new(),
                sequence: 1,
                grounding: Grounding::default(),
                remote: None,
                content: None,
            }],
        });
        let inputs = StampInputs {
            checkouts: Checkouts::Here,
            cwd: Path::new(NOWHERE),
            project_root: Path::new(NOWHERE),
            base_branch: "main",
            session: None,
            follow_up: None,
            completion: None,
            workspace_head: None,
            task_start: None,
        };

        let run = |req: &StampRequest, rec: &TodoRecord| resolve(req, rec, &inputs).map(|r| r.fact);

        // Blank reason refused.
        assert!(refused(run(
            &StampRequest::Irreversibility {
                irreversible: true,
                reason: "   ".into(),
            },
            &rec,
        )));

        // Sign-off refused before classification.
        assert!(refused(run(
            &StampRequest::Approval {
                gate: ApprovalGate::Irreversibility,
                reasoning: None,
            },
            &rec,
        )));

        // Classification admitted and does not complete an attempt.
        let req = StampRequest::Irreversibility {
            irreversible: true,
            reason: "drops legacy column".into(),
        };
        assert!(!super::super::_attempts::completes_attempt(&req));
        let classified = run(&req, &rec).unwrap();
        assert_eq!(
            classified,
            StampFact::Irreversibility {
                irreversible: true,
                reason: "drops legacy column".into(),
            }
        );

        // Once classified, sign-off binds canonical preparation_digest; carry is always refused.
        stamp(&mut rec, 2, classified);
        let expected_target =
            crate::evidence::preparation_digest(&super::super::_ops::artifact_histories(&rec))
                .unwrap();
        let approved = run(
            &StampRequest::Approval {
                gate: ApprovalGate::Irreversibility,
                reasoning: None,
            },
            &rec,
        )
        .unwrap();
        assert!(matches!(
            approved,
            StampFact::Approval {
                gate: ApprovalGate::Irreversibility,
                by: ApprovedBy::Human,
                target,
                source_action: None,
                ..
            } if target == expected_target
        ));
        assert!(refused(run(
            &StampRequest::CarriedApproval {
                gate: ApprovalGate::Irreversibility,
                from: 2,
            },
            &rec,
        )));

        // Task kind refused for both classification and sign-off.
        rec.kind = TodoKind::Task;
        assert!(refused(run(&req, &rec)));
        assert!(refused(run(
            &StampRequest::Approval {
                gate: ApprovalGate::Irreversibility,
                reasoning: None,
            },
            &rec,
        )));
    }
}
