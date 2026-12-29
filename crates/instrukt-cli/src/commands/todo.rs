//! Todo commands: the work record's surfaces (`instrukt todo create|list|
//! show|update|refresh|freeze|unfreeze|remove|reactivate|deliver|stamp|
//! artifacts`), with workflow's `prepare|work` flattened in from
//! [`todo_flow`] (`docs/project/spec/feature/work/`).
//!
//! These subcommands translate between the command line and the work
//! context; `todo_flow.rs` does the same for workflow's subcommands. The
//! one-line abouts below are the `todo --help` contract. The
//! `modules.todos` refusal that names its door covers the whole namespace
//! and runs in [`run`], before dispatch.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context as _, bail};
use instrukt_core::config::{self, Module};
use instrukt_core::git;
use instrukt_core::ids::{CommitSha, RoleName, SessionRef, SnippetId, TodoSlug};
use instrukt_runner::build_computers::Assigning;
use instrukt_runner::interfaces::{CatchUp, ProjectRef, TaskSchedule, TodoKind};
use instrukt_todos::evidence::{
    Actor, ApprovalGate, ApprovedBy, ArtifactName, BuildVerdict, DriftClass, HoldSource,
    ModelProvenance, PreparationReview, ReviewVerdict, StampFact, TaskResult, TodoStatus,
    VerificationDisposition,
};
use instrukt_todos::work::{
    CreateRequest, DiffLine, GitHubCommentStampRequest, GitHubDecisionKind, ListEntry, ManualHold,
    Outcome, Placement, ReflectionStatus, Selection, StampRequest, TodoAddress, TodoId, TodoView,
    UpdateRequest, Work, describe,
};
use jiff::{SignedDuration, Timestamp};

use crate::commands::{todo_flow, todo_reply};
use crate::context::Ctx;

/// The recovery window `remove` reports.
const RECOVERY_WINDOW: SignedDuration = SignedDuration::from_hours(7 * 24);

#[derive(Debug, clap::Args)]
pub struct TodoArgs {
    #[command(subcommand)]
    command: TodoCommand,
}

#[derive(Debug, clap::Subcommand)]
enum TodoCommand {
    /// Record a new todo with its kind and intent.
    Create(CreateArgs),
    /// The project's work: active by default, or iceboxed, removed or delivered.
    List(ListArgs),
    /// A todo's record, evidence, holds, claim and session bindings.
    Show(AddressArg),
    /// Change a todo's metadata, relationships, hold or claim.
    Update(UpdateArgs),
    /// Park a todo in the icebox.
    Freeze(SlugArg),
    /// Return a parked todo to active consideration.
    Unfreeze(SlugArg),
    /// Withdraw a todo, retained for recovery.
    Remove(SlugArg),
    /// Restore withdrawn work.
    Reactivate(ReactivateArgs),
    /// Record the confirmed delivered commit.
    Deliver(DeliverArgs),
    /// Reserve a native role assignment, or record no-start/failure evidence.
    ///
    /// A reservation's reply carries `prior_session` when the role has an
    /// earlier attempt bound on the selected runtime: the session and attempt
    /// number of the most recent such attempt, with its recorded selection and
    /// dispatching session where the record holds them. The reply omits it
    /// otherwise.
    Attempt(AttemptArgs),
    /// Bind a reserved assignment to a native session.
    Bind(BindArgs),
    /// Record an attributed fact bound to evidence.
    Stamp(StampArgs),
    /// Reply on GitHub to a comment or review thread on this todo.
    Reply(todo_reply::ReplyArgs),
    /// List, read, write and diff a todo's artifacts.
    Artifacts(ArtifactsArgs),
    #[command(flatten)]
    Flow(todo_flow::FlowCommand),
}

#[derive(Debug, clap::Args)]
struct AttemptArgs {
    /// The todo's slug.
    slug: TodoSlug,
    /// The assignment's recorded role.
    #[arg(long)]
    role: RoleName,
    /// The procedure snippet recorded with the reservation.
    #[arg(long)]
    procedure: Option<SnippetId>,
    /// The procedure arguments recorded with the reservation.
    #[arg(long, allow_hyphen_values = true)]
    args: Option<String>,
    /// The brief recorded with the reservation.
    #[arg(long)]
    brief: Option<String>,
    /// The retained attempt number for a no-start or failure record.
    #[arg(long)]
    attempt: Option<u64>,
    /// Record that the reservation did not start.
    #[arg(long, conflicts_with="failed", requires_all=["attempt", "reason"])]
    not_started: bool,
    /// Record the stopped attempt's failure and release.
    #[arg(long, requires_all=["attempt", "reason", "evidence"])]
    failed: bool,
    /// The reason recorded for a no-start or failure.
    #[arg(long)]
    reason: Option<String>,
    /// Stopped session evidence as JSON, from a file or `-` for stdin.
    #[arg(long)]
    evidence: Option<String>,
    /// Output the assignment or attempt as JSON.
    #[arg(long)]
    json: bool,
}
#[derive(Debug, clap::Args)]
struct BindArgs {
    /// The todo's slug.
    slug: TodoSlug,
    /// The reservation's role.
    #[arg(long)]
    role: RoleName,
    /// The reservation's attempt number.
    #[arg(long)]
    attempt: u64,
    /// The native session bound to the reservation.
    #[arg(long)]
    session: SessionRef,
    /// The worktree recorded in the workspace reservation.
    #[arg(long)]
    worktree: Option<PathBuf>,
    /// The branch recorded in the workspace reservation.
    #[arg(long)]
    branch: Option<String>,
    /// The base commit recorded in the workspace reservation.
    #[arg(long)]
    base: Option<CommitSha>,
    /// Output the binding as JSON.
    #[arg(long)]
    json: bool,
}
pub(super) fn native_input(source: &str) -> anyhow::Result<String> {
    use std::io::Read as _;
    if source == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        Ok(text)
    } else {
        Ok(std::fs::read_to_string(source).with_context(|| format!("cannot read {source}"))?)
    }
}

#[derive(Debug, clap::Args)]
struct SlugArg {
    /// The todo's slug.
    slug: TodoSlug,
}

#[derive(Debug, clap::Args)]
struct AddressArg {
    /// The live todo's slug, or `<slug>@<identity-prefix>` for a retained
    /// entry.
    #[arg(value_name = "TODO")]
    todo: TodoAddress,
    /// Output structured factual ledger JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct CreateArgs {
    /// The new todo's project-local slug.
    slug: TodoSlug,
    /// The intent: what is requested, as the first `input` version.
    content: String,
    /// feature, change, bug or task.
    #[arg(long)]
    kind: TodoKind,
    /// Write the todo record.
    #[arg(long)]
    approved: bool,
    /// Set the initial status to iceboxed.
    #[arg(long)]
    icebox: bool,
    /// Record a dispatch hold with the todo. Requires `--reason` and `--needs-human`.
    #[arg(long, requires_all = ["reason", "needs_human"], conflicts_with = "icebox")]
    hold: bool,
    /// The reason recorded for the dispatch hold.
    #[arg(long, requires_all = ["hold", "needs_human"])]
    reason: Option<String>,
    /// Whether the dispatch hold waits on a person (`true`) or a condition (`false`).
    #[arg(
        long,
        action = clap::ArgAction::Set,
        value_parser = clap::builder::BoolValueParser::new(),
        value_name = "true|false",
        requires_all = ["hold", "reason"]
    )]
    needs_human: Option<bool>,
    /// Prerequisite todos, as comma-separated slugs.
    #[arg(long, value_name = "SLUGS")]
    after: Option<String>,
    /// The group parent.
    #[arg(long, value_name = "PARENT")]
    group: Option<TodoSlug>,
    /// A task's schedule: an ISO-8601 instant or `cron:<five fields>`.
    #[arg(long, value_name = "VALUE")]
    schedule: Option<String>,
    /// A task's missed-run policy.
    #[arg(long, value_name = "once|skip")]
    catch_up: Option<CatchUpArg>,
    /// Audit-only: whether a human was involved in filing.
    #[arg(
        long,
        action = clap::ArgAction::Set,
        value_parser = clap::builder::BoolValueParser::new(),
        value_name = "true|false"
    )]
    human_involved: Option<bool>,
}

#[derive(Debug, clap::Args)]
struct ListArgs {
    /// The owning project, by its slug on this computer; without it, the
    /// project the caller stands in.
    #[arg(long, value_name = "SLUG")]
    project: Option<instrukt_core::ids::ProjectSlug>,
    /// The icebox instead of active work.
    #[arg(long, conflicts_with_all = ["removed", "delivered"])]
    iceboxed: bool,
    /// Withdrawn work within its recovery window.
    #[arg(long, conflicts_with = "delivered")]
    removed: bool,
    /// Delivered work.
    #[arg(long)]
    delivered: bool,
}

#[derive(Debug, clap::Args)]
struct UpdateArgs {
    /// The todo's slug.
    slug: TodoSlug,
    /// Rename it (refused once implementation starts).
    #[arg(long = "slug", value_name = "NEW_SLUG")]
    new_slug: Option<TodoSlug>,
    /// Change its kind (refused once implementation starts).
    #[arg(long)]
    kind: Option<TodoKind>,
    /// A task's schedule; an empty value clears it.
    #[arg(long, value_name = "VALUE")]
    schedule: Option<String>,
    /// Group it under a parent; an empty value leaves its group.
    #[arg(long, value_name = "PARENT")]
    group: Option<String>,
    /// Replace its prerequisites (comma-separated slugs); empty clears them.
    #[arg(long, value_name = "SLUGS")]
    after: Option<String>,
    /// Place a dispatch hold; needs `--reason` and `--needs-human`.
    #[arg(long, requires_all = ["reason", "needs_human"])]
    hold: bool,
    /// Why the work must wait.
    #[arg(long, requires = "hold")]
    reason: Option<String>,
    /// Whether the dispatch hold waits on a person (`true`) or a condition (`false`);
    /// required with `--hold`, or standalone to update an existing hold in place.
    #[arg(
        long,
        action = clap::ArgAction::Set,
        value_parser = clap::builder::BoolValueParser::new(),
        value_name = "true|false"
    )]
    needs_human: Option<bool>,
    /// Release the dispatch hold.
    #[arg(long)]
    release: bool,
    /// Release the execution claim.
    #[arg(long)]
    unclaim: bool,
    /// Run the todo on the computer of this name (`instrukt fleet computers`), or with `home` on this one: above its limit and room, chosen before the todo starts.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["hold", "release", "unclaim", "force", "kind", "new_slug", "schedule", "group", "after"])]
    computer: Option<String>,
    /// Permit orphaning artifacts in a kind change.
    #[arg(long)]
    force: bool,
}

#[derive(Debug, clap::Args)]
struct ReactivateArgs {
    /// The withdrawn todo's identity, or its slug when unambiguous.
    todo: String,
}

#[derive(Debug, clap::Args)]
struct DeliverArgs {
    /// The todo's slug.
    slug: TodoSlug,
    /// The delivered commit (full SHA).
    #[arg(long)]
    commit: CommitSha,
}

#[derive(Debug, clap::Args)]
struct StampArgs {
    /// The todo's slug.
    slug: TodoSlug,
    /// A review verdict, with `--phase`.
    #[arg(
        long,
        value_name = "approve|needs_work|changes_requested",
        requires = "phase"
    )]
    verdict: Option<VerdictArg>,
    /// The reviewed phase.
    #[arg(long, requires = "verdict")]
    phase: Option<PhaseArg>,
    /// Explicit full commit SHA for a post-attempt `--phase build_review`
    /// co-review verdict revision.
    #[arg(long, value_name = "SHA", requires = "phase")]
    commit: Option<CommitSha>,
    /// Approval of the current prd, with `--by` (or `--carry-from`).
    #[arg(long)]
    prd_approved: bool,
    /// Approval of the current task plan, with `--by` (or `--carry-from`).
    #[arg(long)]
    task_approved: bool,
    /// Human sign-off of the current preparation for an irreversible todo,
    /// with `--by human` or `--github-comment <comment-key>`.
    #[arg(long)]
    irreversible_sign_off: bool,
    /// Record whether the todo crosses a one-way door (`true` or `false`),
    /// with `--reason`.
    #[arg(
        long,
        action = clap::ArgAction::Set,
        value_parser = clap::builder::BoolValueParser::new(),
        value_name = "true|false",
        requires = "reason"
    )]
    irreversible: Option<bool>,
    /// Carry the approval stamp with this number (`todo show` numbers
    /// stamps) to the current evidence.
    #[arg(long, value_name = "STAMP", conflicts_with = "by")]
    carry_from: Option<u64>,
    /// Who approved: a human, the only approver of any human gate.
    #[arg(long, value_name = "human")]
    by: Option<ByArg>,
    /// Record a GitHub owner's decision from a live-verified mention comment
    /// (`issue-comment:<id>`, `pr-review:<id>`, or `pr-review-comment:<id>`).
    #[arg(
        long,
        value_name = "COMMENT_KEY",
        conflicts_with_all = ["by", "carry_from"]
    )]
    github_comment: Option<String>,
    /// Record changes requested on a human approval gate (`prd`, `task`, or
    /// `irreversibility`), bound to `--github-comment <comment-key>`.
    #[arg(
        long,
        value_name = "prd|task|irreversibility",
        requires = "github_comment",
        conflicts_with_all = ["prd_approved", "task_approved", "irreversible_sign_off", "by", "carry_from"]
    )]
    request_changes: Option<GateArg>,
    /// Optional evidence digest (or prefix) currency guard for `--github-comment`.
    #[arg(long, value_name = "DIGEST", requires = "github_comment")]
    digest: Option<String>,
    /// Optional SHA-256 digest (or prefix) returned by `todo stamp` when the
    /// triggering or cited GitHub comment's current admitted text differs from
    /// what was delivered in this turn, confirming fresh re-interpretation.
    #[arg(long, value_name = "DIGEST", requires = "github_comment")]
    comment_digest: Option<String>,
    /// Bind the current `input` version digest as checked, with optional
    /// `--conversation` for observed originating conversation provenance.
    #[arg(long)]
    intent_checked: bool,
    /// Explicitly observed originating conversation (`<runtime>:<id>`) for
    /// `--intent-checked`.
    #[arg(long, value_name = "RUNTIME:ID", requires = "intent_checked")]
    conversation: Option<SessionRef>,
    /// Record a kickback and invalidate the affected plan review.
    #[arg(long, requires = "reason")]
    kickback: bool,
    /// The reason a kickback, unresolved diagnosis or failed outcome
    /// records; with `--by human`, the human's exact words and when they
    /// said them.
    #[arg(long)]
    reason: Option<String>,
    /// Architecture is skipped for this reason.
    #[arg(long, value_name = "REASON")]
    architecture_skipped: Option<String>,
    /// The diagnosis cannot be settled, with `--reason`; holds dispatch.
    #[arg(long, requires = "reason")]
    diagnosis_unresolved: bool,
    /// A drift judgment: artifact, cosmetic|substantive, reason.
    #[arg(long, num_args = 3, value_names = ["ARTIFACT", "CLASS", "REASON"])]
    drift_reviewed: Option<Vec<String>>,
    /// The build starts from the current plan.
    #[arg(long)]
    build_started: bool,
    /// Record build completion at the current commit.
    #[arg(long)]
    build_complete: bool,
    /// Record completion and release the caller's bound attempt, if present.
    #[arg(long)]
    role_complete: bool,
    /// The current deferrals are processed.
    #[arg(long)]
    deferrals_processed: bool,
    /// Record the exact head that passed the integration handoff checks.
    #[arg(long)]
    finalize_ready: bool,
    /// Record a verification disposition for the current commit and
    /// `verification-findings` digest.
    #[arg(long, value_name = "pass|fail|blocked|tier_0_skip|hotfix_deferred")]
    verification: Option<VerificationArg>,
    /// The tracked follow-up todo a hotfix deferral names.
    #[arg(long, value_name = "SLUG", requires = "verification")]
    follow_up: Option<TodoSlug>,
    /// A task firing starts: the unambiguous current occurrence, or `--occurrence`.
    #[arg(long)]
    task_firing_started: bool,
    /// A task execution's result (success delivers a one-off task; error holds it).
    #[arg(long, value_name = "success|error")]
    task_outcome: Option<OutcomeArg>,
    /// The occurrence associated with a task firing start or outcome.
    #[arg(long, value_name = "RFC 3339")]
    occurrence: Option<jiff::Timestamp>,
}

#[derive(Debug, clap::Args)]
struct ArtifactsArgs {
    #[command(subcommand)]
    command: ArtifactsCommand,
}

#[derive(Debug, clap::Subcommand)]
enum ArtifactsCommand {
    /// A todo's artifacts and their retained versions.
    List { slug: TodoAddress },
    /// An artifact's current content.
    Read { slug: TodoAddress, name: String },
    /// Append a version to an artifact; a write that changes nothing records none.
    Write {
        slug: TodoSlug,
        name: String,
        content: String,
    },
    /// The line diff between two retained versions, by digest.
    Diff {
        slug: TodoAddress,
        name: String,
        old_digest: String,
        new_digest: String,
    },
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
enum CatchUpArg {
    Once,
    Skip,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
enum VerdictArg {
    Approve,
    NeedsWork,
    ChangesRequested,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
#[allow(
    clippy::enum_variant_names,
    reason = "the values are the phase names `--phase` takes"
)]
pub(crate) enum PhaseArg {
    PrdReview,
    ArchitectureReview,
    PlanReview,
    BuildReview,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
enum VerificationArg {
    Pass,
    Fail,
    Blocked,
    #[value(name = "tier_0_skip")]
    Tier0Skip,
    HotfixDeferred,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
enum ByArg {
    Human,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
enum GateArg {
    Prd,
    Task,
    Irreversibility,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
enum OutcomeArg {
    Success,
    Error,
}

pub fn run(args: TodoArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    // A list naming its project reads that project's record, wherever the
    // caller stands; it resolves and is refused as every `--project` of the
    // work reads is.
    let root = match &args.command {
        TodoCommand::List(ListArgs {
            project: Some(project),
            ..
        }) => Some(crate::commands::bugs::owning_project(ctx, Some(project))?.1),
        _ => git::worktree_root(&ctx.cwd)?,
    };
    let enabled = config::module_enabled(&ctx.home, root.as_deref(), Module::Todos)
        .context("cannot read the todos module switch")?;
    if !enabled {
        bail!("the todos module is off; switch it on with `modules.todos: true` in instrukt.yaml");
    }
    // What reaches a todo recorded elsewhere is screened there.
    let recorded_here = !crate::wiring::work(ctx)?.runs_for_another(&ctx.cwd)?;
    if let Some(finding) = config::validate_todos_screening(&ctx.home, root.as_deref())
        .context("cannot validate screening configuration for todos")?
        .filter(|_| recorded_here)
    {
        bail!("{}: {}", finding.key, finding.message);
    }
    let command = match args.command {
        TodoCommand::Flow(command) => return todo_flow::run(command, ctx),
        command => command,
    };
    let Some(root) = root else {
        bail!("the work record belongs to a project; run this inside its git repository");
    };
    let env = crate::wiring::environment(ctx)?;
    let runtimes = crate::runtimes::registry();
    let work = Work::new(
        ctx.home.clone(),
        env.clone(),
        ctx.clock.shared(),
        runtimes.clone(),
    )
    .with_github(ctx.github.clone());
    let project = work.project_at(&root)?;
    let session = Session {
        work: &work,
        project: &project,
        cwd: ctx.cwd.clone(),
    };
    // Approval attention runs only after a committed local write.
    let writes = command.can_change_the_record();
    let result = session.dispatch(command, ctx);
    if writes
        && result.is_ok()
        && let Err(error) = instrukt_runner::deliver_approval_attention(
            &ctx.home,
            &env,
            &runtimes,
            Some(&work),
            ctx.clock.now(),
        )
    {
        tracing::warn!(event="approval_attention_pending",error=%error);
    }
    if writes {
        // What the command recorded is announced at once, after the approval
        // attempt released the dispatch lock the runner delivers under.
        instrukt_runner::transport::announce(&ctx.home, ctx.clock.now());
    }
    result
}

impl TodoCommand {
    /// Whether the command can change the work record, and so be followed
    /// by approval attention: every command but the reads of the local
    /// record alone (`list`, `show`, and `artifacts list|read|diff`).
    fn can_change_the_record(&self) -> bool {
        match self {
            TodoCommand::List(_) | TodoCommand::Show(_) | TodoCommand::Reply(_) => false,
            TodoCommand::Artifacts(args) => match &args.command {
                ArtifactsCommand::List { .. }
                | ArtifactsCommand::Read { .. }
                | ArtifactsCommand::Diff { .. } => false,
                ArtifactsCommand::Write { .. } => true,
            },
            TodoCommand::Create(_)
            | TodoCommand::Update(_)
            | TodoCommand::Freeze(_)
            | TodoCommand::Unfreeze(_)
            | TodoCommand::Remove(_)
            | TodoCommand::Reactivate(_)
            | TodoCommand::Deliver(_)
            | TodoCommand::Attempt(_)
            | TodoCommand::Bind(_)
            | TodoCommand::Stamp(_)
            | TodoCommand::Flow(_) => true,
        }
    }
}

struct Session<'a> {
    work: &'a Work,
    project: &'a ProjectRef,
    cwd: PathBuf,
}

impl Session<'_> {
    fn dispatch(&self, command: TodoCommand, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
        let (work, project) = (self.work, self.project);
        match command {
            TodoCommand::Create(args) => self.create(args, ctx),
            TodoCommand::List(args) => {
                let selection = if args.iceboxed {
                    Selection::Iceboxed
                } else if args.removed {
                    Selection::Removed
                } else if args.delivered {
                    Selection::Delivered
                } else {
                    Selection::Active
                };
                let listing = work.list(project, selection)?;
                if listing.entries.is_empty() {
                    ctx.out.line("no todos")?;
                }
                let placed = work.placements()?;
                for entry in &listing.entries {
                    let mut line = list_line(entry);
                    if let Some(computer) = runs_on(&placed, &entry.record.id) {
                        line.push_str(&format!(" · on {computer}"));
                    }
                    ctx.out.line(&line)?;
                }
                // Conditional on recorded board presence so developers can still
                // read the sorting reference after unattended setup.
                if matches!(selection, Selection::Active) && listing.has_board {
                    ctx.out.text(
                        "\nGitHub Projects — sorting reference for new views missing the “Updated” sort\n\
                         “Board” view — “Needs you” ascending (Yes first), then “Updated” descending (newest first).\n\
                         “Needs you” table — “Updated” descending (newest first) only.\n\
                         The “View” menu beside the search bar contains “Sort”. Its “Save changes” control saves that view’s order.\n",
                    )?;
                }
                Ok(ExitCode::SUCCESS)
            }
            TodoCommand::Show(args) => {
                let view = work.show(project, &args.todo)?;
                let runs_on = runs_on(&work.placements()?, &view.record.id);
                let evidence = crate::wiring::work_evidence(ctx)?;
                let env = crate::wiring::environment(ctx)?;
                let ledger_result: anyhow::Result<instrukt_todos::workflow::TodoLedger> =
                    instrukt_todos::workflow::Workflow::new(ctx.home.clone(), evidence, env)
                        .ledger_for_view(&ctx.cwd, &view)
                        .map_err(anyhow::Error::from);
                if args.json {
                    let ledger = ledger_result?;
                    ctx.out.json(&serde_json::json!({
                        "record": {
                            "id": view.record.id,
                            "slug": view.record.slug,
                            "kind": view.record.kind,
                            "status": view.record.status,
                            "revision": view.record.revision,
                            "issue": view.issue,
                            "pull": view.pull,
                        },
                        "computer": runs_on,
                        "ledger": ledger,
                    }))?;
                } else {
                    if let Some(computer) = runs_on {
                        ctx.out.line(&format!("runs on: {computer}"))?;
                    }
                    match ledger_result {
                        Ok(ledger) => ctx.out.text(&render_view(&view, Ok(Some(&ledger))))?,
                        Err(err) => ctx.out.text(&render_view(&view, Err(&err)))?,
                    }
                }
                Ok(ExitCode::SUCCESS)
            }
            TodoCommand::Update(args) => self.update(args, ctx),
            TodoCommand::Freeze(args) => {
                let outcome = work.freeze(project, &args.slug)?;
                ctx.out
                    .line(&format!("parked {} in the icebox", outcome.value.slug))?;
                reflection(ctx, &outcome)
            }
            TodoCommand::Unfreeze(args) => {
                let outcome = work.unfreeze(project, &args.slug)?;
                ctx.out
                    .line(&format!("returned {} to active work", outcome.value.slug))?;
                reflection(ctx, &outcome)
            }
            TodoCommand::Remove(args) => {
                let outcome = work.remove(project, &args.slug)?;
                let record = &outcome.value;
                let until = record
                    .removal
                    .as_ref()
                    .and_then(|r| r.at.checked_add(RECOVERY_WINDOW).ok());
                ctx.out.line(&format!(
                    "withdrew {} ({}); recoverable until {} with `instrukt todo reactivate {}`",
                    record.slug,
                    record.id,
                    until.map(time).unwrap_or_default(),
                    record.id
                ))?;
                reflection(ctx, &outcome)
            }
            TodoCommand::Reactivate(args) => {
                let outcome = work.reactivate(project, &args.todo)?;
                ctx.out.line(&format!(
                    "restored {} ({}) as {}",
                    outcome.value.slug,
                    outcome.value.id,
                    status_word(outcome.value.status)
                ))?;
                reflection(ctx, &outcome)
            }
            TodoCommand::Deliver(args) => {
                let outcome = work.deliver(project, &args.slug, &args.commit)?;
                ctx.activity_ref = Some(args.commit.as_str().to_owned());
                ctx.out.line(&format!(
                    "delivered {} in {}",
                    outcome.value.slug, args.commit
                ))?;
                reflection(ctx, &outcome)
            }
            TodoCommand::Attempt(args) => {
                if args.not_started || args.failed {
                    let evidence = args
                        .evidence
                        .as_deref()
                        .map(native_input)
                        .transpose()?
                        .map(|text| {
                            serde_json::from_str::<instrukt_todos::work::StoppedChild>(&text)
                        })
                        .transpose()?;
                    let outcome = work.resolve_native_attempt(
                        project,
                        &instrukt_todos::work::AttemptResolution {
                            todo: &args.slug,
                            role: &args.role,
                            attempt: args
                                .attempt
                                .ok_or_else(|| anyhow::anyhow!("--attempt required"))?,
                            reason: args.reason.as_deref().unwrap_or(""),
                            evidence: evidence.as_ref(),
                        },
                    )?;
                    ctx.out.json(&outcome.value)?;
                } else {
                    if args.attempt.is_some() || args.reason.is_some() || args.evidence.is_some() {
                        bail!("resolution flags require --not-started or --failed");
                    }
                    let brief = native_input(
                        args.brief
                            .as_deref()
                            .ok_or_else(|| anyhow::anyhow!("reservation requires --brief"))?,
                    )?;
                    let message = match args.procedure.as_ref() {
                        Some(id) => {
                            let entry = instrukt_runner::launch::procedure(&ctx.home, id)?;
                            if entry.role.as_deref() != Some(args.role.as_str()) {
                                bail!("procedure role differs from --role");
                            }
                            instrukt_runner::launch::prepare(
                                &ctx.home,
                                &entry,
                                args.args.as_deref(),
                                Some(&brief),
                            )?
                            .message
                        }
                        None => brief,
                    };
                    let configuration = config::Configuration::load_at(&ctx.home, &ctx.cwd)?;
                    let env = crate::wiring::environment(ctx)?;
                    let dispatch = configuration.get_str("runtime.dispatch", &env)?;
                    let continuation = configuration.get_str("runtime.message_child", &env)?;
                    let reserved = work.prepare_attempt(
                        project,
                        &instrukt_todos::work::AttemptRequest {
                            todo: &args.slug,
                            role: &args.role,
                            procedure: args.procedure.as_ref().map(|id| id.as_str()),
                            args: args.args.as_deref(),
                            brief: &message,
                        },
                    )?;
                    ctx.activity_ref =
                        Some(format!("{}:{}", args.role, reserved.assignment.attempt));
                    let mut reply = serde_json::to_value(&reserved)?;
                    if let Some(reply) = reply.as_object_mut() {
                        reply.insert("dispatch_instruction".into(), dispatch.into());
                        reply.insert("continuation_instruction".into(), continuation.into());
                    }
                    ctx.out.json(&reply)?;
                }
                Ok(ExitCode::SUCCESS)
            }
            TodoCommand::Bind(args) => {
                work.bind_attempt(
                    project,
                    &instrukt_todos::work::NativeBinding {
                        todo: &args.slug,
                        role: &args.role,
                        attempt: args.attempt,
                        session: &args.session,
                        worktree: args.worktree.as_deref(),
                        branch: args.branch.as_deref(),
                        base: args.base.as_ref(),
                    },
                )?;
                ctx.out.json(&serde_json::json!({"role":args.role,"attempt":args.attempt,"session":args.session.to_string(),"bound":true}))?;
                Ok(ExitCode::SUCCESS)
            }
            TodoCommand::Stamp(args) => self.stamp(args, ctx),
            TodoCommand::Reply(args) => todo_reply::run(work, project, args, ctx),
            TodoCommand::Artifacts(args) => self.artifacts(args.command, ctx),
            TodoCommand::Flow(command) => todo_flow::run(command, ctx),
        }
    }

    fn create(&self, args: CreateArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
        if self.work.runs_for_another(&self.cwd)? {
            bail!(
                "the todo of this checkout is recorded on its home computer, where the project's todos are kept; create `{}` there, or ask for it with `instrukt events raise`",
                args.slug
            );
        }
        let request = CreateRequest {
            slug: args.slug.clone(),
            content: args.content,
            kind: args.kind,
            icebox: args.icebox,
            after: slugs(args.after.as_deref())?,
            group: args.group,
            schedule: args
                .schedule
                .as_deref()
                .map(TaskSchedule::parse)
                .transpose()?,
            catch_up: args.catch_up.map(|c| match c {
                CatchUpArg::Once => CatchUp::Once,
                CatchUpArg::Skip => CatchUp::Skip,
            }),
            human_involved: args.human_involved,
            hold: if args.hold {
                let Some(needs_human) = args.needs_human else {
                    bail!("`--hold` requires `--needs-human <true|false>`");
                };
                Some(ManualHold {
                    reason: args.reason.unwrap_or_default(),
                    needs_human,
                })
            } else {
                None
            },
        };
        if request.kind == TodoKind::Bug {
            bail!("bug records are created by `instrukt bugs report '<description>'`");
        }
        if !args.approved {
            ctx.out.line(&format!(
                "No todo created for `{}`. Pass --approved to write the record.",
                args.slug
            ))?;
            return Ok(ExitCode::SUCCESS);
        }
        let outcome = self.work.create(self.project, request)?;
        let record = &outcome.value;
        ctx.activity_ref = Some(record.id.to_string());
        ctx.out.line(&format!(
            "created {} ({}{}) with identity {}",
            record.slug,
            record.kind,
            if record.status == TodoStatus::Iceboxed {
                ", in the icebox"
            } else if record.hold.is_some() {
                ", on hold"
            } else {
                ""
            },
            record.id
        ))?;
        reflection(ctx, &outcome)
    }

    /// Has `todo` run on the computer a person named.
    fn assign(&self, todo: &TodoSlug, named: &str, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
        let env = crate::wiring::environment(ctx)?;
        let root = Some(self.project.root.as_path());
        let config = config::Configuration::load(&ctx.home, root)?;
        let adapter = ctx
            .runtimes
            .adapter(config.runner_runtime()?.name(), &env)?;
        let role = crate::wiring::assignments(ctx)?
            .assignment(self.project, todo)?
            .and_then(|assignment| assignment.orchestrator)
            .ok_or_else(|| anyhow::anyhow!("`{todo}` has no work to start now"))?;
        let assigning = Assigning {
            home: &ctx.home,
            adapter: adapter.as_ref(),
            placements: self.work,
            project: self.project,
            todo,
            role: &role,
            now: ctx.clock.now(),
        };
        if named.eq_ignore_ascii_case("home") {
            assigning.here()?;
            ctx.out
                .line(&format!("{todo} starts on this computer next"))?;
            return Ok(ExitCode::SUCCESS);
        }
        let (name, caution) = assigning.on(named)?;
        ctx.out.line(&format!("{todo} starts on {name} next"))?;
        if let Some(caution) = caution {
            ctx.out.line(&format!("warning: {caution}"))?;
        }
        Ok(ExitCode::SUCCESS)
    }

    fn update(&self, args: UpdateArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
        if let Some(named) = &args.computer {
            return self.assign(&args.slug, named, ctx);
        }
        let (hold, hold_needs_human) = if args.hold {
            let Some(needs_human) = args.needs_human else {
                bail!("`--hold` requires `--needs-human <true|false>`");
            };
            (
                Some(ManualHold {
                    reason: args.reason.unwrap_or_default(),
                    needs_human,
                }),
                None,
            )
        } else {
            (None, args.needs_human)
        };
        let request = UpdateRequest {
            slug: args.new_slug,
            kind: args.kind,
            schedule: args
                .schedule
                .map(|value| {
                    if value.trim().is_empty() {
                        Ok(None)
                    } else {
                        TaskSchedule::parse(&value).map(Some)
                    }
                })
                .transpose()?,
            group: args
                .group
                .map(|value| {
                    if value.trim().is_empty() {
                        Ok(None)
                    } else {
                        value.parse::<TodoSlug>().map(Some)
                    }
                })
                .transpose()?,
            after: args.after.as_deref().map(|v| slugs(Some(v))).transpose()?,
            hold,
            hold_needs_human,
            release: args.release,
            unclaim: args.unclaim,
            force: args.force,
        };
        let events = crate::wiring::event_log(ctx);
        let outcome = self
            .work
            .update(self.project, &args.slug, request, Some(events.as_ref()))?;
        ctx.out
            .line(&format!("updated {}", outcome.value.record.slug))?;
        for warning in &outcome.value.warnings {
            ctx.out.line(&format!("warning: {warning}"))?;
        }
        reflection(ctx, &outcome)
    }

    fn stamp(&self, args: StampArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
        let outcome = match parse_stamp(&args)? {
            ParsedStamp::GitHubComment(gh_request) => {
                self.work
                    .stamp_from_github_comment(self.project, &args.slug, &gh_request)?
            }
            ParsedStamp::Local(request) => {
                let events = crate::wiring::event_log(ctx);
                let caller_role =
                    crate::authorization::caller(ctx)?.map(|(assignment, _)| assignment.role);
                self.work.stamp_with(
                    self.project,
                    &args.slug,
                    &request,
                    &self.cwd,
                    Some(events.as_ref()),
                    &instrukt_todos::work::StampOptions {
                        caller_role: caller_role.as_ref(),
                        presence: None,
                    },
                )?
            }
        };
        ctx.activity_ref = Some(format!("stamp:{}:{}", args.slug, outcome.value.sequence));
        ctx.out.line(&format!(
            "stamped {}: {}",
            args.slug,
            fact(&outcome.value.fact)
        ))?;
        reflection(ctx, &outcome)
    }

    fn artifacts(&self, command: ArtifactsCommand, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
        let (work, project) = (self.work, self.project);
        match command {
            ArtifactsCommand::List { slug } => {
                let artifacts = work.list_artifacts(project, &slug)?;
                if artifacts.is_empty() {
                    ctx.out.line("no artifacts")?;
                }
                for artifact in &artifacts {
                    ctx.out.text(&render_artifact(artifact))?;
                }
            }
            ArtifactsCommand::Read { slug, name } => {
                let content = work.read_artifact(project, &slug, &name)?;
                ctx.out.text(&content)?;
                if !content.ends_with('\n') {
                    ctx.out.line("")?;
                }
            }
            ArtifactsCommand::Write {
                slug,
                name,
                content,
            } => {
                let outcome = work.write_artifact(project, &slug, &name, &content)?;
                ctx.activity_ref = Some(format!("{name}@{}", outcome.value.digest));
                ctx.out
                    .line(&format!("wrote {name} of {slug}: {}", outcome.value.digest))?;
                return reflection(ctx, &outcome);
            }
            ArtifactsCommand::Diff {
                slug,
                name,
                old_digest,
                new_digest,
            } => {
                for line in work.diff_artifact(project, &slug, &name, &old_digest, &new_digest)? {
                    ctx.out.line(&match line {
                        DiffLine::Same(text) => format!(" {text}"),
                        DiffLine::Removed(text) => format!("-{text}"),
                        DiffLine::Added(text) => format!("+{text}"),
                    })?;
                }
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

#[derive(Debug)]
enum ParsedStamp {
    Local(StampRequest),
    GitHubComment(GitHubCommentStampRequest),
}

fn parse_stamp(args: &StampArgs) -> anyhow::Result<ParsedStamp> {
    let any_approval = args.prd_approved || args.task_approved || args.irreversible_sign_off;
    if args.occurrence.is_some() && !(args.task_firing_started || args.task_outcome.is_some()) {
        bail!("`--occurrence` names the occurrence of `--task-firing-started` or `--task-outcome`");
    }
    if (args.carry_from.is_some() || args.by.is_some()) && !any_approval {
        bail!(
            "`--by` and `--carry-from` go with `--prd-approved`, `--task-approved`, or `--irreversible-sign-off`"
        );
    }

    let mut forms: Vec<ParsedStamp> = Vec::new();
    let reason = || args.reason.clone().unwrap_or_default();
    if let (Some(verdict), Some(phase)) = (args.verdict, args.phase) {
        forms.push(ParsedStamp::Local(verdict_request(
            verdict,
            phase,
            args.commit.clone(),
        )?));
    } else if args.commit.is_some() {
        bail!("`--commit` goes only with `--verdict ... --phase build_review`");
    }
    for (set, gate) in [
        (args.prd_approved, ApprovalGate::Prd),
        (args.task_approved, ApprovalGate::Task),
        (args.irreversible_sign_off, ApprovalGate::Irreversibility),
    ] {
        if !set {
            continue;
        }
        if let Some(comment_key) = args.github_comment.as_deref() {
            forms.push(ParsedStamp::GitHubComment(GitHubCommentStampRequest {
                kind: GitHubDecisionKind::Approve(gate),
                comment_key: comment_key.to_owned(),
                digest_prefix: args.digest.clone(),
                comment_digest_prefix: args.comment_digest.clone(),
            }));
        } else if let Some(from) = args.carry_from {
            forms.push(ParsedStamp::Local(StampRequest::CarriedApproval {
                gate,
                from,
            }));
        } else if matches!(args.by, Some(ByArg::Human)) {
            forms.push(ParsedStamp::Local(StampRequest::Approval {
                gate,
                reasoning: args.reason.clone(),
            }));
        } else {
            bail!(
                "an approval names who approved with `--by human`, or carries one with `--carry-from <stamp>`"
            );
        }
    }
    if let Some(gate) = args.request_changes {
        let Some(comment_key) = args.github_comment.as_deref() else {
            bail!("`--request-changes` requires `--github-comment <comment-key>`");
        };
        forms.push(ParsedStamp::GitHubComment(GitHubCommentStampRequest {
            kind: GitHubDecisionKind::RequestChanges(match gate {
                GateArg::Prd => ApprovalGate::Prd,
                GateArg::Task => ApprovalGate::Task,
                GateArg::Irreversibility => ApprovalGate::Irreversibility,
            }),
            comment_key: comment_key.to_owned(),
            digest_prefix: args.digest.clone(),
            comment_digest_prefix: args.comment_digest.clone(),
        }));
    }
    if let Some(irreversible) = args.irreversible {
        forms.push(ParsedStamp::Local(StampRequest::Irreversibility {
            irreversible,
            reason: reason(),
        }));
    }
    if args.intent_checked {
        forms.push(ParsedStamp::Local(StampRequest::IntentChecked {
            conversation: args.conversation.clone(),
        }));
    }
    if args.kickback {
        forms.push(ParsedStamp::Local(StampRequest::Kickback {
            reason: reason(),
        }));
    }
    if let Some(skip) = &args.architecture_skipped {
        forms.push(ParsedStamp::Local(StampRequest::ArchitectureSkipped {
            reason: skip.clone(),
        }));
    }
    if args.diagnosis_unresolved {
        forms.push(ParsedStamp::Local(StampRequest::DiagnosisUnresolved {
            reason: reason(),
        }));
    }
    if let Some(parts) = &args.drift_reviewed {
        let [artifact, class, why] = parts.as_slice() else {
            bail!("`--drift-reviewed` takes an artifact, cosmetic|substantive and a reason");
        };
        let class = match class.as_str() {
            "cosmetic" => DriftClass::Cosmetic,
            "substantive" => DriftClass::Substantive,
            other => bail!("`{other}` is not a drift class: cosmetic or substantive"),
        };
        forms.push(ParsedStamp::Local(StampRequest::DriftReviewed {
            artifact: ArtifactName::new(artifact.clone()),
            class,
            reason: why.clone(),
        }));
    }
    for (set, form) in [
        (args.build_started, StampRequest::BuildStarted),
        (args.build_complete, StampRequest::BuildComplete),
        (args.role_complete, StampRequest::RoleComplete),
        (args.deferrals_processed, StampRequest::DeferralsProcessed),
        (args.finalize_ready, StampRequest::FinalizeReady),
        (
            args.task_firing_started,
            StampRequest::TaskFiringStarted {
                occurrence: args.occurrence,
            },
        ),
    ] {
        if set {
            forms.push(ParsedStamp::Local(form));
        }
    }
    if let Some(disposition) = args.verification {
        forms.push(ParsedStamp::Local(StampRequest::VerificationDisposition {
            disposition: match disposition {
                VerificationArg::Pass => VerificationDisposition::Pass,
                VerificationArg::Fail => VerificationDisposition::Fail,
                VerificationArg::Blocked => VerificationDisposition::Blocked,
                VerificationArg::Tier0Skip => VerificationDisposition::Tier0Skip,
                VerificationArg::HotfixDeferred => VerificationDisposition::HotfixDeferred,
            },
            follow_up: args.follow_up.clone(),
        }));
    }
    if let Some(result) = args.task_outcome {
        forms.push(ParsedStamp::Local(StampRequest::TaskOutcome {
            result: match result {
                OutcomeArg::Success => TaskResult::Success,
                OutcomeArg::Error => TaskResult::Error,
            },
            reason: args.reason.clone(),
            occurrence: args.occurrence,
        }));
    }

    if args.github_comment.is_some() {
        if args.reason.is_some()
            || forms
                .iter()
                .any(|form| matches!(form, ParsedStamp::Local(_)))
        {
            bail!(
                "`--github-comment` goes only with `--prd-approved`, `--task-approved`, `--irreversible-sign-off`, or `--request-changes <prd|task|irreversibility>` (and optional `--digest`); GitHub approvals retain the owner's comment words from GitHub, not `--reason`"
            );
        }
        return match forms.len() {
            1 => Ok(forms.remove(0)),
            0 => bail!(
                "`--github-comment` requires `--prd-approved`, `--task-approved`, `--irreversible-sign-off`, or `--request-changes <prd|task|irreversibility>`"
            ),
            _ => bail!("one stamp records one fact; name a single gate decision"),
        };
    }

    match forms.len() {
        1 => Ok(forms.remove(0)),
        0 => bail!("name the fact to stamp; `instrukt todo stamp --help` lists the forms"),
        _ => bail!("one stamp records one fact; name a single form"),
    }
}

fn verdict_request(
    verdict: VerdictArg,
    phase: PhaseArg,
    commit: Option<CommitSha>,
) -> anyhow::Result<StampRequest> {
    let preparation = |phase| {
        if commit.is_some() {
            bail!("`--commit` goes only with `--phase build_review`");
        }
        match verdict {
            VerdictArg::Approve => Ok(StampRequest::PreparationVerdict {
                phase,
                verdict: ReviewVerdict::Approve,
            }),
            VerdictArg::NeedsWork => Ok(StampRequest::PreparationVerdict {
                phase,
                verdict: ReviewVerdict::NeedsWork,
            }),
            VerdictArg::ChangesRequested => {
                bail!("a preparation review's verdict is approve or needs_work")
            }
        }
    };
    match phase {
        PhaseArg::PrdReview => preparation(PreparationReview::PrdReview),
        PhaseArg::ArchitectureReview => preparation(PreparationReview::ArchitectureReview),
        PhaseArg::PlanReview => preparation(PreparationReview::PlanReview),
        PhaseArg::BuildReview => match verdict {
            VerdictArg::Approve => Ok(StampRequest::BuildVerdict {
                verdict: BuildVerdict::Approve,
                commit,
            }),
            VerdictArg::ChangesRequested => Ok(StampRequest::BuildVerdict {
                verdict: BuildVerdict::ChangesRequested,
                commit,
            }),
            VerdictArg::NeedsWork => {
                bail!("a build review's verdict is approve or changes_requested")
            }
        },
    }
}

fn slugs(list: Option<&str>) -> anyhow::Result<Vec<TodoSlug>> {
    list.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<TodoSlug>().map_err(anyhow::Error::from))
        .collect()
}

/// The reflection line every change prints.
pub(crate) fn reflection<T>(ctx: &mut Ctx, outcome: &Outcome<T>) -> anyhow::Result<ExitCode> {
    for path in &outcome.docs_changed {
        ctx.out
            .line(&format!("documentation to commit: {}", path.display()))?;
    }
    ctx.out.line(&format!(
        "reflection: {}",
        reflection_word(&outcome.reflection)
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn reflection_word(status: &ReflectionStatus) -> String {
    match status {
        ReflectionStatus::Reflected => "reflected to GitHub".to_owned(),
        ReflectionStatus::Pending(reason) => format!("pending: {}", describe(reason)),
    }
}

/// The name of the other computer `todo` runs on, if it runs on one.
fn runs_on(placed: &[Placement], todo: &TodoId) -> Option<String> {
    let placed = placed.iter().find(|placed| placed.todo == *todo)?;
    let name = placed.name.clone();
    Some(name.unwrap_or_else(|| placed.computer.to_string()))
}

fn list_line(entry: &ListEntry) -> String {
    let record = &entry.record;
    let mut parts = vec![
        record.slug.to_string(),
        record.kind.to_string(),
        status_word(record.status).to_owned(),
    ];
    if !record.after.is_empty() && !entry.ready {
        let after: Vec<&str> = record.after.iter().map(|r| r.slug.as_str()).collect();
        parts.push(format!("waits for {}", after.join(", ")));
    }
    if let Some(hold) = &record.hold {
        parts.push(format!("on hold: {}", hold.reason));
    }
    match (&record.claim, &entry.claimed_on) {
        (Some(_), None) => parts.push("claimed here".to_owned()),
        (Some(_), Some(machine)) => parts.push(format!("claimed on {machine}")),
        (None, _) => {}
    }
    if let ReflectionStatus::Pending(_) = &entry.reflection {
        parts.push("reflection pending".to_owned());
    }
    parts.join(" · ")
}

fn render_view(
    view: &TodoView,
    ledger: Result<Option<&instrukt_todos::workflow::TodoLedger>, &anyhow::Error>,
) -> String {
    let record = &view.record;
    let mut out = Vec::new();
    out.push(format!(
        "{} · {} · {}",
        record.slug,
        record.kind,
        status_word(record.status)
    ));
    out.push(format!("identity: {}", record.id));
    out.push(format!("record status: {}", view.record_status));
    out.push(format!(
        "created: {} by {}{}",
        time(record.created),
        actor(&record.created_by),
        match record.human_involved {
            Some(true) => " (human involved)",
            Some(false) => " (no human involved)",
            None => "",
        }
    ));
    out.push(format!("revision: {}", record.revision));
    let intent = record
        .artifact(instrukt_todos::evidence::artifact_names::INPUT)
        .and_then(|a| a.versions.last());
    if let Some(intent) = intent {
        out.push("intent:".to_owned());
        match &intent.content {
            Some(content) => out.extend(content.lines().map(|l| format!("  {l}"))),
            None => out.push("  (content not on this computer)".to_owned()),
        }
    }
    out.push(format!("reflection: {}", reflection_word(&view.reflection)));
    if let Some(issue) = view.issue {
        out.push(format!("issue: #{issue}"));
    }
    if let Some(pull) = view.pull {
        out.push(format!("pull request: #{pull}"));
    }
    out.push(match &record.claim {
        Some(claim) => format!(
            "claim: held since {}{}",
            time(claim.at),
            claim
                .session
                .as_ref()
                .map(|s| format!(" by session {s}"))
                .unwrap_or_default()
        ),
        None => "claim: not held".to_owned(),
    });
    out.push(match &record.hold {
        Some(hold) => {
            let waits = if hold.needs_human {
                "waits on person"
            } else {
                "waits on condition"
            };
            let wait_provenance =
                if hold.needs_human_by != hold.by || hold.needs_human_at != hold.at {
                    format!(
                        " — stated by {} at {}",
                        actor(&hold.needs_human_by),
                        time(hold.needs_human_at)
                    )
                } else {
                    String::new()
                };
            format!(
                "hold: {} ({}, {waits}{wait_provenance}, by {}, {})",
                hold.reason,
                match hold.source {
                    HoldSource::Manual => "manual",
                    HoldSource::GitHub => "github",
                    HoldSource::Automatic => "automatic",
                },
                actor(&hold.by),
                time(hold.at)
            )
        }
        None => "hold: none".to_owned(),
    });
    if let Some(group) = &record.group {
        out.push(format!("group: {}", group.slug));
    }
    if !view.children.is_empty() {
        let children: Vec<&str> = view.children.iter().map(|c| c.slug.as_str()).collect();
        out.push(format!("children: {}", children.join(", ")));
    }
    if !view.prerequisites.is_empty() {
        let after: Vec<String> = view
            .prerequisites
            .iter()
            .map(|p| match p.status {
                Some(status) => format!("{} ({})", p.slug, status_word(status)),
                None => format!("{} (status unknown here)", p.slug),
            })
            .collect();
        out.push(format!("prerequisites: {}", after.join(", ")));
    }
    if let Some(schedule) = &record.schedule {
        out.push(format!(
            "schedule: {} (catch up: {})",
            match schedule {
                TaskSchedule::At(at) => time(*at),
                TaskSchedule::Cron(cron) => format!("cron:{cron}"),
            },
            match record.catch_up {
                CatchUp::Once => "once",
                CatchUp::Skip => "skip",
            }
        ));
    }
    if let Some(delivery) = &record.delivery {
        out.push(format!(
            "delivered: {} at {} by {}",
            delivery.commit,
            time(delivery.at),
            actor(&delivery.by)
        ));
    }
    if let Some(removal) = &record.removal {
        out.push(format!("withdrawn: {}", time(removal.at)));
        if let Some(branch) = &removal.branch {
            out.push(format!(
                "  released branch {} at {}",
                branch.name, branch.head
            ));
        }
        for worktree in &removal.worktrees {
            out.push(format!("  released worktree {}", worktree.display()));
        }
    }
    if !record.bindings.is_empty() {
        out.push("sessions:".to_owned());
        for binding in &record.bindings {
            let a = &binding.attempt;
            out.push(format!(
                "  {}/{}: {}",
                binding.role,
                a.number,
                binding
                    .session
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "start pending".into())
            ));
            out.push(format!("    key: {}", a.semantic_key));
            if let Some(occurrence) = a.occurrence {
                out.push(format!("    occurrence: {}", time(occurrence)));
            }
            if let Some(instrukt_runner::interfaces::TaskRunAuthorization::Authorized {
                plan,
                ..
            }) = &a.task_run
            {
                out.push(format!("    plan: {} (#{})", plan.digest, plan.sequence));
            }
            if let Some(branch) = &a.branch {
                out.push(format!(
                    "    branch: {branch}; base: {}",
                    a.base_head
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_else(|| "unknown".into())
                ));
            }
            if let Some(path) = &binding.worktree {
                out.push(format!("    worktree: {}", path.display()));
            }
            if let Some(sequence) = a.completion_sequence {
                out.push(format!(
                    "    completion: stamp #{sequence}; head: {}",
                    a.completed_head
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_else(|| "unknown".into())
                ));
            }
            if let Some(reason) = &a.failure_reason {
                out.push(format!(
                    "    failed: {reason}; preserved head: {}",
                    a.failure_head
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_else(|| "unknown".into())
                ));
            }
            if let Some(workspace) = &a.failure_workspace {
                out.push(format!("    retained workspace: {workspace}"));
            }
            if let Some(at) = a.released_at {
                out.push(format!("    released: {}", time(at)));
            }
        }
    }
    if !record.hold_history.is_empty() {
        out.push("released holds:".to_owned());
        for released in &record.hold_history {
            out.push(format!(
                "  {} (released {} by {})",
                released.hold.reason,
                time(released.released),
                actor(&released.by)
            ));
        }
    }
    out.push("artifacts:".to_owned());
    if record.artifacts.is_empty() {
        out.push("  none".to_owned());
    }
    let mut text = out.join("\n") + "\n";
    for artifact in &record.artifacts {
        text.push_str(&indent(&render_artifact(artifact)));
    }
    let mut stamps = vec!["stamps:".to_owned()];
    if record.stamps.is_empty() {
        stamps.push("  none".to_owned());
    }
    for stamp in &record.stamps {
        stamps.push(format!(
            "  #{} {} {} — by {}{}{}{}{}",
            stamp.sequence,
            time(stamp.at),
            fact(&stamp.fact),
            actor(&stamp.actor),
            stamp
                .source_comment_key
                .as_ref()
                .map(|k| format!(" ({k})"))
                .unwrap_or_default(),
            stamp
                .role
                .as_ref()
                .map(|r| format!(" as {r}"))
                .unwrap_or_default(),
            match (&stamp.model_provenance, &stamp.model) {
                (ModelProvenance::Reported, Some(model)) =>
                    format!(", model {} {}", model.model, model.version),
                (ModelProvenance::Unknown, _) => ", model unknown".to_owned(),
                _ => String::new(),
            },
            stamp
                .eval_fingerprint
                .as_ref()
                .map(|f| format!(", eval {f}"))
                .unwrap_or_default()
        ));
    }
    text.push_str(&(stamps.join("\n") + "\n"));
    match ledger {
        Ok(Some(ledger)) if view.record.status == TodoStatus::Active => {
            let mut extras = Vec::new();
            if ledger.workspace.branch.is_some() || ledger.workspace.worktree_exists {
                extras.push("workspace:".to_owned());
                if let Some(branch) = &ledger.workspace.branch {
                    extras.push(format!("  branch: {branch}"));
                }
                if let Some(path) = &ledger.workspace.worktree_path {
                    let clean = match ledger.workspace.worktree_clean {
                        Some(true) => "clean",
                        Some(false) => "dirty",
                        None => "absent",
                    };
                    extras.push(format!("  worktree: {} ({clean})", path.display()));
                }
                if let Some(head) = &ledger.workspace.worktree_head {
                    extras.push(format!("  head: {head}"));
                }
                if let Some(remote) = &ledger.workspace.remote_head {
                    extras.push(format!(
                        "  remote: {remote} ({})",
                        if ledger.workspace.pushed {
                            "in sync"
                        } else {
                            "behind local"
                        }
                    ));
                }
            }
            let mut open_findings = Vec::new();
            for r in &ledger.preparation_reviews {
                if r.open_findings {
                    open_findings.push(format!("{} ({})", r.phase, r.report_digest));
                }
            }
            if let Some(br) = &ledger.build_review
                && br.open_findings
            {
                open_findings.push(format!("build_review ({})", br.report_digest));
            }
            if !open_findings.is_empty() {
                extras.push(format!("open findings: {}", open_findings.join(", ")));
            }
            if let Some(irr) = &ledger.irreversibility {
                extras.push(format!(
                    "irreversible: {} ({}; by {} #{})",
                    irr.irreversible, irr.reason, irr.by, irr.sequence
                ));
            }
            match &ledger.gates.irreversibility_sign_off {
                instrukt_todos::workflow::ApprovalStatus::NotRequired => {}
                instrukt_todos::workflow::ApprovalStatus::Pending {
                    approver,
                    target_digest: Some(target_digest),
                } => {
                    extras.push(format!(
                        "irreversibility sign-off: pending {approver} approval ({target_digest})"
                    ));
                }
                instrukt_todos::workflow::ApprovalStatus::Pending {
                    approver,
                    target_digest: None,
                } => {
                    extras.push(format!(
                        "irreversibility sign-off: pending {approver} approval"
                    ));
                }
                instrukt_todos::workflow::ApprovalStatus::Approved { by, target_digest } => {
                    let who = match by {
                        ApprovedBy::Human => "human",
                        ApprovedBy::Peer => "peer",
                    };
                    extras.push(format!(
                        "irreversibility sign-off: approved by {who} ({target_digest})"
                    ));
                }
            }
            if !extras.is_empty() {
                text.push_str(&(extras.join("\n") + "\n"));
            }
        }
        Err(err) if view.record.status == TodoStatus::Active => {
            text.push_str(&format!("ledger: unavailable ({err})\n"));
        }
        _ => {}
    }
    text
}

fn render_artifact(artifact: &instrukt_todos::work::Artifact) -> String {
    let mut lines = vec![format!(
        "{} ({} version{})",
        artifact.name,
        artifact.versions.len(),
        if artifact.versions.len() == 1 {
            ""
        } else {
            "s"
        }
    )];
    for version in &artifact.versions {
        lines.push(format!(
            "  {} by {} at {}{}",
            version.digest,
            actor(&version.writer),
            time(version.created),
            if version.content.is_some() {
                ""
            } else {
                " (content not on this computer)"
            }
        ));
    }
    lines.join("\n") + "\n"
}

fn indent(text: &str) -> String {
    text.lines().map(|l| format!("  {l}\n")).collect()
}

/// A stamp's fact and the evidence it binds, in words.
fn fact(fact: &StampFact) -> String {
    match fact {
        StampFact::PreparationVerdict {
            phase,
            verdict,
            target,
            report,
        } => format!(
            "{} verdict {} — target {target}, report {report}",
            match phase {
                PreparationReview::PrdReview => "prd_review",
                PreparationReview::ArchitectureReview => "architecture_review",
                PreparationReview::PlanReview => "plan_review",
            },
            match verdict {
                ReviewVerdict::Approve => "approve",
                ReviewVerdict::NeedsWork => "needs_work",
            }
        ),
        StampFact::BuildVerdict {
            verdict,
            target,
            report,
        } => format!(
            "build_review verdict {} — commit {target}, report {report}",
            match verdict {
                BuildVerdict::Approve => "approve",
                BuildVerdict::ChangesRequested => "changes_requested",
            }
        ),
        StampFact::Approval {
            gate,
            by,
            target,
            carried_from,
            carried_stamp,
            reasoning,
            decision_words,
            source_comment_url,
            writers,
            source_action,
        } => format!(
            "{} approved by {} — {target}{}{}{}{}{}{}",
            match gate {
                ApprovalGate::Prd => "prd",
                ApprovalGate::Task => "task plan",
                ApprovalGate::Irreversibility => "irreversibility",
            },
            match by {
                ApprovedBy::Human => "a human",
                ApprovedBy::Peer => "a peer",
            },
            carried_from
                .as_ref()
                .map(|digest| match carried_stamp {
                    Some(stamp) => format!(", carried from approval #{stamp} of {digest}"),
                    None => format!(", carried from {digest}"),
                })
                .unwrap_or_default(),
            source_comment_url
                .as_ref()
                .map(|u| format!(", source {u}"))
                .unwrap_or_default(),
            source_action
                .as_ref()
                .map(|a| format!(
                    ", action #{}#{} ({} {})",
                    a.issue, a.action_id, a.label, a.event
                ))
                .unwrap_or_default(),
            writers
                .as_ref()
                .filter(|w| !w.is_empty())
                .map(|w| format!(", writers {}", w.join(", ")))
                .unwrap_or_default(),
            reasoning
                .as_ref()
                .map(|r| format!(" — reason: {r}"))
                .unwrap_or_default(),
            decision_words
                .as_ref()
                .filter(|w| !w.is_empty())
                .map(|w| format!(" — words: {w}"))
                .unwrap_or_default()
        ),
        StampFact::IntentChecked {
            input,
            conversation,
        } => match conversation {
            Some(conversation) => {
                format!("intent checked — input {input} against conversation {conversation}")
            }
            None => format!("intent checked — input {input}"),
        },
        StampFact::Kickback {
            reason,
            input,
            invalidated_plan,
            ..
        } => format!(
            "kickback: {reason} — input {input}{}",
            invalidated_plan
                .as_ref()
                .map(|p| format!(", invalidated plan {p}"))
                .unwrap_or_default()
        ),
        StampFact::ArchitectureSkipped { reason } => format!("architecture skipped: {reason}"),
        StampFact::DiagnosisSettled { diagnosis } => {
            format!("diagnosis settled — diagnosis {diagnosis}")
        }
        StampFact::DiagnosisUnresolved { diagnosis, reason } => {
            format!("diagnosis unresolved: {reason} — diagnosis {diagnosis}")
        }
        StampFact::DriftReviewed {
            artifact,
            class,
            reason,
            examined,
            ..
        } => format!(
            "drift in {artifact} reviewed as {}: {reason} — examined {examined}",
            match class {
                DriftClass::Cosmetic => "cosmetic",
                DriftClass::Substantive => "substantive",
            }
        ),
        StampFact::BuildStarted { base, plan } => match plan {
            Some(plan) => format!("build started — base {base}, plan {plan}"),
            None => format!("build started — base {base}"),
        },
        StampFact::PreparationHeadReviewed {
            verdict,
            head,
            report,
        } => format!(
            "preparation head: {}; {head}; report {report}",
            match verdict {
                ReviewVerdict::Approve => "approve",
                ReviewVerdict::NeedsWork => "needs_work",
            }
        ),
        StampFact::RoleComplete {
            head,
            role,
            attempt,
            ..
        } => {
            let mut text = "role complete".to_owned();
            if let (Some(role), Some(attempt)) = (role, attempt) {
                use std::fmt::Write as _;
                let _ = write!(text, " — {role}/{attempt}");
            }
            if let Some(head) = head {
                use std::fmt::Write as _;
                let _ = write!(text, " head {head}");
            }
            text
        }
        StampFact::BuildComplete { head } => format!("build complete — head {head}"),
        StampFact::DeferralsProcessed { deferrals } => {
            format!("deferrals processed — deferrals {deferrals}")
        }
        StampFact::VerificationDisposition {
            disposition,
            commit,
            report,
            follow_up,
        } => format!(
            "verification {disposition} — commit {commit}, report {report}{}",
            follow_up
                .as_ref()
                .map(|todo| format!(", follow-up {} ({})", todo.slug, todo.id))
                .unwrap_or_default()
        ),
        StampFact::FinalizeReady { commit } => format!("finalize ready — commit {commit}"),
        StampFact::TaskFiringStarted { occurrence } => {
            format!("task firing started — occurrence {}", time(*occurrence))
        }
        StampFact::TaskOutcome {
            occurrence,
            result,
            reason,
        } => format!(
            "task outcome {}{} — occurrence {}",
            match result {
                TaskResult::Success => "success",
                TaskResult::Error => "error",
            },
            reason
                .as_ref()
                .map(|r| format!(": {r}"))
                .unwrap_or_default(),
            time(*occurrence)
        ),
        StampFact::ChangesRequested {
            gate,
            target,
            reason,
            source_comment_url,
            writers,
            ..
        } => format!(
            "changes requested on {}: {reason}{}{}{}",
            match gate {
                ApprovalGate::Prd => "prd",
                ApprovalGate::Task => "task plan",
                ApprovalGate::Irreversibility => "irreversibility",
            },
            target
                .as_ref()
                .map(|t| format!(" — {t}"))
                .unwrap_or_default(),
            source_comment_url
                .as_ref()
                .map(|u| format!(", source {u}"))
                .unwrap_or_default(),
            writers
                .as_ref()
                .filter(|w| !w.is_empty())
                .map(|w| format!(", writers {}", w.join(", ")))
                .unwrap_or_default()
        ),
        StampFact::WorkGateHeld { plan } => match plan {
            Some(plan) => format!("work gate held — plan {plan}"),
            None => "work gate held — fast track".to_owned(),
        },
        StampFact::WorkGateReleased { plan } => match plan {
            Some(plan) => format!("work gate released — plan {plan}"),
            None => "work gate released — fast track".to_owned(),
        },
        StampFact::Irreversibility {
            irreversible,
            reason,
        } => format!("irreversible: {irreversible} — {reason}"),
        StampFact::IrreversibilityWait { target } => {
            format!("irreversibility wait — preparation {target}")
        }
    }
}

fn actor(actor: &Actor) -> String {
    match actor {
        Actor::Session(session) => format!("session {session}"),
        Actor::GitHub { login } => format!("@{login}"),
        Actor::Person { name } => name.clone(),
    }
}

fn time(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn status_word(status: TodoStatus) -> &'static str {
    match status {
        TodoStatus::Active => "active",
        TodoStatus::Iceboxed => "iceboxed",
        TodoStatus::StructuralHolder => "structural holder",
        TodoStatus::Delivered => "delivered",
        TodoStatus::Removed => "withdrawn",
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::{TodoArgs, TodoCommand};

    #[derive(Debug, clap::Parser)]
    struct Cli {
        #[command(flatten)]
        todo: TodoArgs,
    }

    #[test]
    fn create_hold_requires_explicit_needs_human_with_no_default() {
        assert!(
            Cli::try_parse_from([
                "todo",
                "create",
                "demo",
                "Intent.",
                "--kind",
                "change",
                "--approved",
                "--hold",
                "--reason",
                "waiting",
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "todo",
                "create",
                "demo",
                "Intent.",
                "--kind",
                "change",
                "--approved",
                "--needs-human",
                "false",
            ])
            .is_err()
        );
        let parsed = Cli::try_parse_from([
            "todo",
            "create",
            "demo",
            "Intent.",
            "--kind",
            "change",
            "--approved",
            "--hold",
            "--reason",
            "waiting",
            "--needs-human",
            "false",
        ])
        .unwrap();
        let TodoCommand::Create(args) = parsed.todo.command else {
            panic!("expected create command");
        };
        assert!(args.hold);
        assert_eq!(args.needs_human, Some(false));
    }

    #[test]
    fn update_hold_requires_needs_human_and_standalone_needs_human_parses() {
        assert!(
            Cli::try_parse_from(["todo", "update", "demo", "--hold", "--reason", "waiting",])
                .is_err()
        );
        let parsed =
            Cli::try_parse_from(["todo", "update", "demo", "--needs-human", "false"]).unwrap();
        let TodoCommand::Update(args) = parsed.todo.command else {
            panic!("expected update command");
        };
        assert!(!args.hold);
        assert_eq!(args.needs_human, Some(false));
    }

    #[test]
    fn github_comment_stamp_rejects_occurrence_reason_and_mixed_forms() {
        let parse = |argv: &[&str]| {
            let parsed = Cli::try_parse_from(argv).unwrap();
            let TodoCommand::Stamp(args) = parsed.todo.command else {
                panic!("expected stamp command");
            };
            super::parse_stamp(&args)
        };

        let err = parse(&[
            "todo",
            "stamp",
            "demo",
            "--github-comment",
            "issue-comment:1",
            "--prd-approved",
            "--occurrence",
            "2026-01-01T00:00:00Z",
        ])
        .unwrap_err();
        assert!(err.to_string().contains("--occurrence"), "{err}");

        let err = parse(&[
            "todo",
            "stamp",
            "demo",
            "--github-comment",
            "issue-comment:1",
            "--prd-approved",
            "--reason",
            "looks good",
        ])
        .unwrap_err();
        assert!(err.to_string().contains("--github-comment"), "{err}");

        let err = parse(&[
            "todo",
            "stamp",
            "demo",
            "--github-comment",
            "issue-comment:1",
            "--prd-approved",
            "--build-started",
        ])
        .unwrap_err();
        assert!(err.to_string().contains("--github-comment"), "{err}");

        let ok = parse(&[
            "todo",
            "stamp",
            "demo",
            "--github-comment",
            "issue-comment:1",
            "--request-changes",
            "prd",
        ])
        .unwrap();
        assert!(matches!(ok, super::ParsedStamp::GitHubComment(_)));
    }
}
