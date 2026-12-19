//! Private inspection and explicit owner decision commands for contributor
//! pull-request intake (`instrukt review outside list|show|adopt|decline`).
//!
//! Gated behind `installation-write` so focused worker roles (reviewers,
//! todo owners, builders) never read pre-adoption outside PR advice or adopt
//! untrusted proposals.

use std::process::ExitCode;

use anyhow::bail;
use instrukt_core::git;
use instrukt_core::ids::{CommitSha, TodoSlug};
use instrukt_todos::work::{
    Work,
    intake::{self, OutsidePrRecord},
};

use crate::context::Ctx;

#[derive(Debug, clap::Args)]
pub struct OutsideArgs {
    #[command(subcommand)]
    command: OutsideCommand,
}

#[derive(Debug, clap::Subcommand)]
enum OutsideCommand {
    /// List tracked outside pull requests and their current intake status.
    List,
    /// Show the private assessment, screening flag, and exact head SHA for an
    /// outside pull request.
    Show(OutsideShowArgs),
    /// Explicitly adopt an assessed outside pull request at an exact 40-char
    /// head SHA into an ordinary tracked `change` todo.
    Adopt(OutsideAdoptArgs),
    /// Explicitly decline an outside pull request at an exact 40-char head SHA
    /// and close it on GitHub without creating a todo or running code locally.
    Decline(OutsideDeclineArgs),
}

#[derive(Debug, clap::Args)]
struct OutsideShowArgs {
    /// The pull request number.
    pull: u64,
    /// Optional exact 40-character head commit SHA (defaults to latest tracked).
    #[arg(long)]
    head: Option<String>,
}

#[derive(Debug, clap::Args)]
struct OutsideAdoptArgs {
    /// The pull request number.
    pull: u64,
    /// The exact 40-character head commit SHA put to the owner.
    #[arg(long)]
    head: String,
    /// Optional custom todo slug (defaults to `pr-<N>-<title>`).
    #[arg(long)]
    slug: Option<String>,
    /// Optional non-machine owner identifier recorded on public surfaces.
    #[arg(long)]
    actor: Option<String>,
}

#[derive(Debug, clap::Args)]
struct OutsideDeclineArgs {
    /// The pull request number.
    pull: u64,
    /// The exact 40-character head commit SHA being declined.
    #[arg(long)]
    head: String,
    /// Optional concise decline reason posted on the pull request.
    #[arg(long)]
    reason: Option<String>,
    /// Optional non-machine owner identifier recorded on public surfaces.
    #[arg(long)]
    actor: Option<String>,
}

pub fn run(args: OutsideArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let Some(root) = git::worktree_root(&ctx.cwd)? else {
        bail!(
            "contributor pull-request intake belongs to a project; run this inside its git repository"
        );
    };
    let env = crate::wiring::environment(ctx)?;
    let work = Work::new(
        ctx.home.clone(),
        env,
        ctx.clock.shared(),
        crate::runtimes::registry(),
    )
    .with_github(ctx.github.clone());
    let project = work.project_at(&root)?;
    match args.command {
        OutsideCommand::List => {
            let rows = intake::list(&work, &project.slug)?;
            if rows.is_empty() {
                ctx.out.line("no tracked outside pull requests")?;
                return Ok(ExitCode::SUCCESS);
            }
            for row in rows {
                ctx.out.line(&format_list_row(&row))?;
            }
            Ok(ExitCode::SUCCESS)
        }
        OutsideCommand::Show(show) => {
            let head = match show.head {
                Some(raw) => Some(parse_head(&raw)?),
                None => None,
            };
            let Some(row) = intake::show(&work, &project.slug, show.pull, head.as_ref())? else {
                bail!("no tracked outside pull request #{}", show.pull);
            };
            ctx.out.line(&format_detail(&row))?;
            Ok(ExitCode::SUCCESS)
        }
        OutsideCommand::Adopt(adopt) => {
            let head = parse_head(&adopt.head)?;
            let slug = match adopt.slug {
                Some(raw) => Some(
                    TodoSlug::parse(&raw)
                        .map_err(|err| anyhow::anyhow!("invalid slug `{raw}`: {err}"))?,
                ),
                None => None,
            };
            let actor = sanitize_explicit_actor(adopt.actor.as_deref());
            let outcome = intake::adopt_via_cli(
                &work,
                &project,
                adopt.pull,
                &head,
                slug,
                actor,
                ctx.clock.now(),
            )?;
            ctx.activity_ref = Some(format!("outside-pr:{}:{}", adopt.pull, outcome.todo_slug));
            ctx.out.line(&format!(
                "adopted PR #{} at {} into todo `{}` (review base {})",
                outcome.pr_number, outcome.head_sha, outcome.todo_slug, outcome.review_base_sha
            ))?;
            Ok(ExitCode::SUCCESS)
        }
        OutsideCommand::Decline(decline) => {
            let head = parse_head(&decline.head)?;
            let actor = sanitize_explicit_actor(decline.actor.as_deref());
            intake::decline_via_cli(
                &work,
                &project,
                decline.pull,
                &head,
                actor,
                decline.reason.as_deref(),
                ctx.clock.now(),
            )?;
            ctx.activity_ref = Some(format!("outside-pr:{}:declined", decline.pull));
            ctx.out.line(&format!(
                "declined and closed PR #{} at {}",
                decline.pull, head
            ))?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn parse_head(raw: &str) -> anyhow::Result<CommitSha> {
    CommitSha::parse(raw)
        .map_err(|err| anyhow::anyhow!("invalid 40-character head SHA `{raw}`: {err}"))
}

/// Returns the explicitly provided owner identifier when non-empty; never reads
/// `$USER` or other environment-derived machine-local operational identity.
fn sanitize_explicit_actor(explicit: Option<&str>) -> Option<&str> {
    explicit.map(str::trim).filter(|s| !s.is_empty())
}

fn format_list_row(row: &OutsidePrRecord) -> String {
    let short = &row.head_sha.as_str()[..12];
    let state = match row.decision {
        Some(intake::DecisionKind::Adopted) => format!(
            "adopted -> {}",
            row.adopted_todo_slug
                .as_ref()
                .map(|s| s.as_str())
                .unwrap_or("?")
        ),
        Some(intake::DecisionKind::Declined) => "declined".to_owned(),
        None => {
            if let Some(a) = &row.assessment {
                let flag = if row.screening_flagged == Some(true) {
                    " [flagged]"
                } else {
                    ""
                };
                format!("assessed ({}{flag})", a.recommendation.as_str())
            } else {
                format!("stage1:{}", row.stage1_status.as_str())
            }
        }
    };
    format!(
        "#{} · {} · {} · @{} · {}",
        row.pr_number, short, state, row.pr_author, row.pr_title
    )
}

fn format_detail(row: &OutsidePrRecord) -> String {
    let mut lines = vec![
        format!("PR #{}: {}", row.pr_number, row.pr_title),
        format!("URL: {}", row.pr_url),
        format!("Author: @{}", row.pr_author),
        format!("Head SHA: {}", row.head_sha),
        format!("Proposal digest: {}", row.proposal_digest),
        format!("Stage 1 mechanical bar: {}", row.stage1_status.as_str()),
    ];
    if !row.stage1_findings.is_empty() {
        lines.push("Stage 1 findings:".to_owned());
        for f in &row.stage1_findings {
            lines.push(format!("  - {f}"));
        }
    }
    if let Some(flagged) = row.screening_flagged {
        lines.push(format!(
            "Untrusted-text screening: {} (advisory only, never a safety guarantee)",
            if flagged { "flagged" } else { "not flagged" }
        ));
    }
    if let Some(a) = &row.assessment {
        lines.push(String::new());
        lines.push("Advisory tool-less assessment (read original PR before deciding):".to_owned());
        lines.push(format!("  Recommendation: {}", a.recommendation.as_str()));
        lines.push(format!("  Summary: {}", a.summary));
        lines.push(format!("  Problem bar: {}", a.problem_judgment));
        lines.push(format!(
            "  Change & verification bar: {}",
            a.change_verification_judgment
        ));
        lines.push(format!("  Doc snippets: {}", a.doc_snippet_judgment));
    }
    if let Some(decision) = row.decision {
        lines.push(String::new());
        lines.push(format!(
            "Decision: {} by {} ({}) at {}",
            decision.as_str(),
            row.decision_actor.as_deref().unwrap_or("?"),
            row.decision_source.as_deref().unwrap_or("?"),
            row.decided_at.as_deref().unwrap_or("?"),
        ));
        if let Some(slug) = &row.adopted_todo_slug {
            lines.push(format!("Adopted todo: {slug}"));
        }
    }
    lines.join("\n")
}
