//! Review evidence and co-review commands:
//! `instrukt review record|exempt|show|export|import|read|reply|owner-approve`
//! (`project/instrukt/spec/feature/work/github-apps`,
//! `project/instrukt/spec/feature/work/review-conversation`).

use std::io::Read as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context as _, bail};
use instrukt_core::config::Configuration;
use instrukt_core::git;
use instrukt_core::ids::CommitSha;
use instrukt_runner::interfaces::ProjectRef;
use instrukt_runner::review::RuntimePresence;
use instrukt_runner::state::RunnerState;
use instrukt_todos::work::review::{self, OwnerApproveMode, ReviewProject, Verdict};

use crate::context::Ctx;

#[derive(Debug, clap::Args)]
pub struct ReviewArgs {
    #[command(subcommand)]
    command: ReviewCommand,
}

#[derive(Debug, clap::Subcommand)]
enum ReviewCommand {
    /// Record the calling session's verdict of the commits after the base
    /// up to the head, with the complete report.
    Record(RecordArgs),
    /// Record that a commit the canonical branch does not contain owes no
    /// independent review, with its basis.
    Exempt(ExemptArgs),
    /// What this computer holds of a commit's review evidence.
    Show(ShowArgs),
    /// Hand the project's review evidence that stands on this computer off
    /// into one file.
    Export(ExportArgs),
    /// Take in an export written on another computer, or on this one.
    Import(ImportArgs),
    /// Live-read admitted pull-request co-review input without writing state.
    Read(ReadArgs),
    /// Post the reviewer bot's reply to a pull-request co-review item or ask
    /// an owner a question.
    Reply(ReplyArgs),
    /// Record an owner's verbal approval on their own pull request or carry
    /// an owner approval to a later approved head.
    OwnerApprove(OwnerApproveArgs),
    /// Inspect and explicitly adopt or decline outside contributor pull requests.
    Outside(super::review_outside::OutsideArgs),
}

#[derive(Debug, clap::Args)]
struct ReadArgs {
    /// The pull request number.
    #[arg(long)]
    pull: u64,
    /// Specific comment or review key (`issue-comment:<id>`, `pr-review:<id>`,
    /// or `pr-review-comment:<id>`); omit to read all pending co-review inputs.
    #[arg(long, value_name = "COMMENT_KEY")]
    comment: Option<String>,
}

#[derive(Debug, clap::Args)]
struct ReplyArgs {
    /// The pull request number.
    #[arg(long)]
    pull: u64,
    /// Target comment or review key (`issue-comment:<id>`, `pr-review:<id>`,
    /// or `pr-review-comment:<id>`). Required unless `--ask-owner` is set.
    #[arg(long, value_name = "COMMENT_KEY")]
    comment: Option<String>,
    /// Reply body posted as the reviewer bot.
    #[arg(long, value_name = "TEXT")]
    body: String,
    /// Mark this reply as an owner question, engaging the pull request's owner gate.
    #[arg(long)]
    ask_owner: bool,
}

#[derive(Debug, clap::Args)]
struct OwnerApproveArgs {
    /// The pull request number.
    #[arg(long)]
    pull: u64,
    /// The full 40-character head commit SHA being approved.
    #[arg(long)]
    head: String,
    /// Verbal approval comment key on a pull request authored by the owner.
    #[arg(
        long,
        value_name = "COMMENT_KEY",
        conflicts_with = "carry_from",
        required_unless_present = "carry_from"
    )]
    comment: Option<String>,
    /// Prior head SHA whose recorded owner approval is carried to `--head`.
    #[arg(
        long,
        value_name = "PRIOR_HEAD",
        conflicts_with = "comment",
        required_unless_present = "comment"
    )]
    carry_from: Option<String>,
}

#[derive(Debug, clap::Args)]
struct ExportArgs {
    /// The file to write.
    #[arg(long)]
    to: PathBuf,
}

#[derive(Debug, clap::Args)]
struct ImportArgs {
    /// The export file.
    file: PathBuf,
    /// Which verdict stands for a commit of which the file and this
    /// computer hold two different ones.
    #[arg(long, value_parser = statement)]
    standing: Option<review::Statement>,
}

fn statement(text: &str) -> Result<review::Statement, String> {
    match text {
        "imported" => Ok(review::Statement::Imported),
        "held" => Ok(review::Statement::Held),
        _ => Err(format!("`{text}` is neither `imported` nor `held`")),
    }
}

#[derive(Debug, clap::Args)]
struct RecordArgs {
    /// The full id of the reviewed head commit.
    #[arg(long)]
    head: String,
    /// The full id of the commit the review started from: the pinned base
    /// or one of its ancestors.
    #[arg(long)]
    base: String,
    /// The verdict.
    #[arg(long, value_parser = verdict)]
    verdict: Verdict,
    /// The complete review report: a file, or `-` for standard input.
    #[arg(long)]
    report: PathBuf,
}

#[derive(Debug, clap::Args)]
struct ExemptArgs {
    /// The full id of the exempted commit.
    #[arg(long)]
    commit: String,
    /// Why the commit owes no independent review.
    #[arg(long)]
    basis: String,
}

#[derive(Debug, clap::Args)]
struct ShowArgs {
    /// The full id of the commit.
    sha: String,
}

fn verdict(text: &str) -> Result<Verdict, String> {
    Verdict::parse(text).ok_or_else(|| format!("`{text}` is neither `approve` nor `needs_work`"))
}

pub fn run(args: ReviewArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    match args.command {
        ReviewCommand::Record(args) => record(args, ctx),
        ReviewCommand::Exempt(args) => exempt(args, ctx),
        ReviewCommand::Show(args) => show(&args, ctx),
        ReviewCommand::Export(args) => export(&args, ctx),
        ReviewCommand::Import(args) => import(&args, ctx),
        ReviewCommand::Read(args) => read(&args, ctx),
        ReviewCommand::Reply(args) => reply(&args, ctx),
        ReviewCommand::OwnerApprove(args) => owner_approve(&args, ctx),
        ReviewCommand::Outside(args) => super::review_outside::run(args, ctx),
    }
}

fn export(args: &ExportArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let (project, _) = standing_project(ctx)?;
    let exported = review::export(&ctx.home, &project, &args.to, ctx.clock.now())?;
    ctx.activity_ref = Some(exported.digest.to_string());
    ctx.out.line(&format!(
        "exported {} verdicts, {} exemptions and {} derived approvals to {} ({}); they are handed off from this computer",
        exported.verdicts,
        exported.exemptions,
        exported.derived,
        args.to.display(),
        exported.digest
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn read(args: &ReadArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let (project, _) = standing_project(ctx)?;
    let clock = ctx.clock.clone();
    let result = review::read_review_inputs(
        &ctx.home,
        &project,
        &ctx.github,
        &ctx.screening_gate,
        args.pull,
        args.comment.as_deref(),
        &|| clock.now(),
    )?;
    ctx.out.line(&format!(
        "pull #{} head {} base {} author {} (owner_gated={}, owner_approved={})",
        result.pull_request,
        result.head,
        result.base,
        result.pr_author,
        result.owner_gated,
        result.owner_approved_on_head
    ))?;
    if result.items.is_empty() {
        ctx.out.line("no pending admitted co-review inputs")?;
        return Ok(ExitCode::SUCCESS);
    }
    for item in &result.items {
        let diff = match (&item.diff_path, item.diff_line) {
            (Some(path), Some(line)) => format!(" diff={path}:{line}"),
            (Some(path), None) => format!(" diff={path}"),
            _ => String::new(),
        };
        let state = item
            .review_state
            .as_deref()
            .map(|s| format!(" state={s}"))
            .unwrap_or_default();
        ctx.out.line(&format!(
            "item {} ({}) thread={}{}{} author={} writers={} owners_only={} at={} url={}",
            item.comment_key,
            item.surface_kind,
            item.thread_key,
            diff,
            state,
            item.author_login,
            item.writers.join(","),
            item.owners_only,
            item.created_at,
            item.comment_url
        ))?;
        ctx.out.text(&indent(&item.stripped_body))?;
        if item.omitted_context_count > 0 {
            ctx.out.line(&format!(
                "  context: ({} earlier comments omitted)",
                item.omitted_context_count
            ))?;
        }
        for entry in &item.context {
            match entry {
                review::ReadContextEntry::Comment {
                    comment_key,
                    author_login,
                    created_at,
                    body,
                    ..
                } => {
                    ctx.out.line(&format!(
                        "  context {comment_key} by {author_login} at {created_at}"
                    ))?;
                    ctx.out.text(&indent(body))?;
                }
                review::ReadContextEntry::Withheld {
                    comment_key,
                    author_login,
                    ..
                } => {
                    ctx.out.line(&format!(
                        "  context {comment_key} by {author_login}: [withheld by safety screening]"
                    ))?;
                }
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn reply(args: &ReplyArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let (project, _) = standing_project(ctx)?;
    let (caller, recorded) = crate::authorization::caller_identity(ctx)?;
    let caller_role = recorded.map(|(assignment, _)| assignment.role);
    let env = crate::wiring::environment(ctx)?;
    let runtimes = crate::runtimes::registry();
    let state = RunnerState::new(&ctx.home);
    let work = crate::wiring::work_instance(ctx)?;
    let presence = RuntimePresence::new(
        &ctx.home,
        &env,
        &runtimes,
        &state,
        Some(&work),
        &project.slug,
        ctx.clock.now(),
    );
    let clock = ctx.clock.clone();
    let request = review::ReviewReplyRequest {
        pull_request: args.pull,
        comment: args.comment.clone(),
        body: args.body.clone(),
        ask_owner: args.ask_owner,
        caller,
        caller_role,
    };
    let outcome = review::reply_review(
        &ctx.home,
        &project,
        &ctx.github,
        &request,
        &presence,
        &|| clock.now(),
    )?;
    ctx.activity_ref = Some(outcome.comment_key.clone());
    ctx.out.line(&format!(
        "replied on pull #{}: {} ({}){}",
        args.pull,
        outcome.comment_url,
        outcome.comment_key,
        if outcome.owner_gate_recorded {
            " [owner gate engaged]"
        } else {
            ""
        }
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn owner_approve(args: &OwnerApproveArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let (project, _) = standing_project(ctx)?;
    let (caller, recorded) = crate::authorization::caller_identity(ctx)?;
    let caller_role = recorded.map(|(assignment, _)| assignment.role);
    let env = crate::wiring::environment(ctx)?;
    let runtimes = crate::runtimes::registry();
    let state = RunnerState::new(&ctx.home);
    let work = crate::wiring::work_instance(ctx)?;
    let presence = RuntimePresence::new(
        &ctx.home,
        &env,
        &runtimes,
        &state,
        Some(&work),
        &project.slug,
        ctx.clock.now(),
    );
    let mode = match (&args.comment, &args.carry_from) {
        (Some(comment), None) => OwnerApproveMode::Comment(comment.clone()),
        (None, Some(prior)) => OwnerApproveMode::CarryFrom(prior.clone()),
        _ => bail!("specify exactly one of `--comment <key>` or `--carry-from <prior-head>`"),
    };
    let clock = ctx.clock.clone();
    let request = review::OwnerApproveRequest {
        pull_request: args.pull,
        head: args.head.clone(),
        mode,
        caller,
        caller_role,
    };
    let approval = review::record_owner_approval(
        &ctx.home,
        &project,
        &ctx.github,
        &request,
        &presence,
        &|| clock.now(),
    )?;
    ctx.activity_ref = Some(format!("{}#{}", approval.head_commit, approval.source_ref));
    ctx.out.line(&format!(
        "recorded owner approval on pull #{} head {} ({}, source {})",
        approval.pull_request,
        approval.head_commit,
        approval.source_kind.as_str(),
        approval.source_ref
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn import(args: &ImportArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let (project, _) = standing_project(ctx)?;
    let imported = review::import(
        &ctx.home,
        &project.slug,
        &args.file,
        args.standing,
        ctx.clock.now(),
    )?;
    ctx.out.line(&format!(
        "imported: {} verdicts now stand here, {} were already current, {} pairs were settled by the statement",
        imported.standing, imported.unchanged, imported.set_aside
    ))?;
    Ok(ExitCode::SUCCESS)
}

/// The project the caller stands in, with its configuration.
fn standing_project(ctx: &Ctx) -> anyhow::Result<(ReviewProject, Configuration)> {
    let Some(root) = git::worktree_root(&ctx.cwd)? else {
        bail!("review evidence belongs to a project; run this inside its git repository");
    };
    let config = Configuration::load(&ctx.home, Some(&root))?;
    let Some(slug) = config.project()? else {
        bail!(
            "{} is not an adopted project; review evidence belongs to one",
            root.display()
        );
    };
    Ok((review::project(slug, &root), config))
}

/// `project` as the checkout the caller stands in has it.
fn standing_in(ctx: &Ctx, project: &ReviewProject) -> anyhow::Result<ProjectRef> {
    Ok(ProjectRef {
        slug: project.slug.clone(),
        root: git::worktree_root(&ctx.cwd)?.context("outside a git repository")?,
    })
}

fn caller(
    ctx: &Ctx,
    config: &Configuration,
) -> anyhow::Result<Option<instrukt_core::ids::SessionRef>> {
    Ok(config.caller(&crate::wiring::environment(ctx)?)?)
}

fn record(args: RecordArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let (project, config) = standing_project(ctx)?;
    let report = if args.report.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context("cannot read the report from standard input")?;
        text
    } else {
        std::fs::read_to_string(&args.report)
            .with_context(|| format!("cannot read the report {}", args.report.display()))?
    };
    let request = review::RecordRequest {
        head: args.head,
        base: args.base,
        verdict: args.verdict,
        report,
        caller: caller(ctx, &config)?,
    };
    let env = crate::wiring::environment(ctx)?;
    let runtimes = crate::runtimes::registry();
    let state = RunnerState::new(&ctx.home);
    let work = crate::wiring::work_instance(ctx)?;
    let presence = RuntimePresence::new(
        &ctx.home,
        &env,
        &runtimes,
        &state,
        Some(&work),
        &project.slug,
        ctx.clock.now(),
    );
    let recorded = work.record_review(&standing_in(ctx, &project)?, &request, &presence)?;
    ctx.activity_ref = Some(format!("{}@v{}", recorded.head, recorded.version));
    ctx.out.line(&format!(
        "recorded {} version {}: {} {} {}",
        recorded.head,
        recorded.version,
        request.verdict.as_str(),
        recorded.name,
        recorded.moment
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn exempt(args: ExemptArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let (project, config) = standing_project(ctx)?;
    let request = review::ExemptRequest {
        commit: args.commit,
        basis: args.basis,
        caller: caller(ctx, &config)?,
    };
    let work = crate::wiring::work_instance(ctx)?;
    let exemption = work.exempt_from_review(&standing_in(ctx, &project)?, &request)?;
    ctx.activity_ref = Some(exemption.commit.as_str().to_owned());
    ctx.out.line(&format!(
        "exempted {}: {}",
        exemption.commit, exemption.basis
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn show(args: &ShowArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let (project, _) = standing_project(ctx)?;
    let commit = CommitSha::parse(&args.sha)
        .map_err(|_| anyhow::anyhow!("`{}` is not a full commit id", args.sha))?;
    let work = crate::wiring::work_instance(ctx)?;
    let evidence = work.review_evidence(&standing_in(ctx, &project)?, &commit)?;
    if evidence.settlements.is_empty() && evidence.exemption.is_none() && evidence.derived.is_none()
    {
        ctx.out.line(&format!(
            "{commit}: this computer holds no review evidence of it"
        ))?;
        return Ok(ExitCode::SUCCESS);
    }
    for settlement in &evidence.settlements {
        ctx.out.line(&format!(
            "head verdict ({}{}, since {})",
            settlement.standing.as_str(),
            settlement
                .cause
                .as_ref()
                .map(|cause| format!(" by {cause}"))
                .unwrap_or_default(),
            settlement.changed_at
        ))?;
        for version in &settlement.versions {
            ctx.out.line(&format!(
                "  version {}: {} {} moment {}, recorded {} on {} by {}{}",
                version.number,
                version.verdict.as_str(),
                version.name,
                version.moment,
                version.recorded_at,
                version.recorded_on,
                version.reviewer,
                version
                    .entered_by
                    .as_ref()
                    .map(|s| format!(", entered by {s}"))
                    .unwrap_or_default()
            ))?;
            ctx.out.line(&format!(
                "    pinned base {}{}{}",
                version.base,
                if version.base_on_canonical {
                    ""
                } else {
                    " (not on the canonical branch)"
                },
                version
                    .request
                    .map(|n| format!(", answers request {n}"))
                    .unwrap_or_default()
            ))?;
            if !version.unattributed.is_empty() {
                ctx.out.line(&format!(
                    "    commits naming no authoring session: {}",
                    version
                        .unattributed
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ))?;
            }
            ctx.out.text(&indent(&version.report))?;
        }
    }
    if let Some(exemption) = &evidence.exemption {
        ctx.out.line(&format!(
            "exemption: {} (declared by {}{}, recorded {} on {})",
            exemption.basis,
            exemption
                .declared_by
                .as_ref()
                .map_or_else(|| "no resolved session".to_owned(), ToString::to_string),
            if exemption.names_session {
                ""
            } else {
                "; the commit names no authoring session"
            },
            exemption.recorded_at,
            exemption.recorded_on
        ))?;
    }
    if let Some(derived) = &evidence.derived {
        ctx.out.line(&format!(
            "derived approval: {} moment {}, against canonical head {}, {} {}{}",
            derived.name,
            derived.moment,
            derived.canonical,
            if derived.imported {
                "brought by an import"
            } else {
                "recorded by this computer's tick"
            },
            derived.recorded_at,
            derived
                .withdrawn
                .as_ref()
                .map(|(at, uncovered)| format!("; withdrawn {at}, {uncovered} found uncovered"))
                .unwrap_or_default()
        ))?;
        ctx.out.text(&indent(&derived.coverage))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn indent(report: &str) -> String {
    let mut text: String = report
        .lines()
        .map(|line| format!("    | {line}\n"))
        .collect();
    if text.is_empty() {
        text.push('\n');
    }
    text
}
