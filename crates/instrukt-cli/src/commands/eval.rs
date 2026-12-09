//! Evaluation commands: `instrukt eval report` and `instrukt eval query`
//! (`project/instrukt/spec/feature/work/eval-report`,
//! `project/instrukt/spec/feature/work/eval-query`).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, bail};
use instrukt_core::git;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::MachineId;
use instrukt_runner::interfaces::HistoryScope;
use instrukt_todos::eval::{self, HomeEvalScope, Lens, QueryFilter};
use instrukt_todos::work::Work;
use jiff::Timestamp;

use crate::context::Ctx;

const DEFAULT_REPORT_PATH: &str = ".instrukt/eval/index.html";

#[derive(Debug, clap::Args)]
pub struct EvalArgs {
    #[command(subcommand)]
    command: EvalCommand,
}

#[derive(Debug, clap::Subcommand)]
enum EvalCommand {
    /// Write an HTML report of delivery outcomes and behavior measures, by
    /// project or company and evaluation window, with the model a separate
    /// dimension.
    Report(ReportArgs),
    /// Query recorded evaluation evidence through a named read-only lens.
    Query(QueryArgs),
}

#[derive(Debug, clap::Args)]
struct QueryArgs {
    /// Lens to evaluate: summary, activity, bypasses, workspaces, docs, or refusals.
    lens: Lens,
    /// Start of the history range: a date (`2026-10-01`, midnight UTC) or RFC 3339 date-time.
    #[arg(long, value_parser = since)]
    since: Option<Timestamp>,
    /// Narrow to one doctrine window (eval fingerprint).
    #[arg(long)]
    window: Option<String>,
    /// Narrow to one project slug.
    #[arg(long, conflicts_with = "company")]
    project: Option<ProjectSlug>,
    /// Narrow to one company slug.
    #[arg(long, conflicts_with = "project")]
    company: Option<ProjectSlug>,
    /// Narrow to one model identifier (provider, model, or `provider/model`).
    #[arg(long)]
    model: Option<String>,
    /// Narrow to specific computer identities; repeatable.
    #[arg(long = "computer", value_parser = computer)]
    computers: Vec<MachineId>,
    /// Emit structured JSON instead of readable text.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct ReportArgs {
    /// The start of the history range: a date (`2026-10-01`, from midnight
    /// UTC) or an RFC 3339 date-time.
    #[arg(long, value_parser = since)]
    since: Option<Timestamp>,
    #[arg(long, help = format!("Where to write the HTML; defaults to the project's `{DEFAULT_REPORT_PATH}`."))]
    out: Option<PathBuf>,
    /// Narrow the report to this computer, by its instrukt computer
    /// identity; repeatable. Without it the report covers this computer and
    /// every member of the fleet, and may wait up to 120 s for their
    /// answers.
    #[arg(long = "computer", value_parser = computer)]
    computers: Vec<MachineId>,
}

/// `--computer`: an instrukt computer identity.
fn computer(text: &str) -> Result<MachineId, String> {
    MachineId::parse(text).ok_or_else(|| {
        format!("`{text}` is not a computer identity: 16 to 64 lowercase hexadecimal characters")
    })
}

/// `--since`: a date from midnight UTC, or an RFC 3339 date-time.
fn since(text: &str) -> Result<Timestamp, String> {
    if let Ok(at) = text.parse::<Timestamp>() {
        return Ok(at);
    }
    text.parse::<jiff::civil::Date>()
        .ok()
        .and_then(|date| date.to_zoned(jiff::tz::TimeZone::UTC).ok())
        .map(|zoned| zoned.timestamp())
        .ok_or_else(|| format!("`{text}` is neither a date (YYYY-MM-DD) nor an RFC 3339 date-time"))
}

pub fn run(args: EvalArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    match args.command {
        EvalCommand::Report(args) => report(args, ctx),
        EvalCommand::Query(args) => query(args, ctx),
    }
}

fn resolve_home_eval_scope(ctx: &Ctx) -> anyhow::Result<HomeEvalScope> {
    match crate::wiring::company(&ctx.meter).history_scope(&ctx.home) {
        Ok(HistoryScope::Company(company)) => return Ok(HomeEvalScope::Company(company)),
        Ok(HistoryScope::Operator) => {}
        Err(error) => bail!("cannot determine home scope: {}", error.0),
    }
    if let Some((assignment, _)) = crate::authorization::caller(ctx)?
        && let Some(company) = assignment.company
    {
        return Ok(HomeEvalScope::Company(company));
    }
    Ok(HomeEvalScope::Operator)
}

fn query(args: QueryArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let home_scope = resolve_home_eval_scope(ctx)?;
    let env = crate::wiring::environment(ctx)?;
    let runtimes = crate::runtimes::registry();
    let work = Work::new(
        ctx.home.clone(),
        env.clone(),
        ctx.clock.shared(),
        runtimes.clone(),
    );
    let filter = QueryFilter {
        since: args.since,
        window: args.window,
        project: args.project,
        company: args.company,
        model: args.model,
        computers: args.computers,
        home_scope,
    };
    let result = eval::query_covering(
        &ctx.home,
        &env,
        &work,
        &runtimes,
        args.lens,
        &filter,
        ctx.clock.now(),
    );
    if args.json {
        ctx.out.json(&result)?;
    } else {
        ctx.out.line(eval::render_query_text(&result).trim_end())?;
    }
    Ok(ExitCode::SUCCESS)
}

fn report(args: ReportArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let home_scope = resolve_home_eval_scope(ctx)?;
    let work = Work::new(
        ctx.home.clone(),
        crate::wiring::environment(ctx)?,
        ctx.clock.shared(),
        crate::runtimes::registry(),
    );
    let current = match git::worktree_root(&ctx.cwd)? {
        Some(root) => match work.project_at(&root) {
            Ok(project) => Some((project.slug, root)),
            Err(instrukt_todos::work::WorkError::NoProject) if args.out.is_some() => None,
            Err(error) => return Err(error.into()),
        },
        None => None,
    };
    let out = match args.out {
        Some(path) if path.is_absolute() => path,
        Some(path) => ctx.cwd.join(path),
        None => match &current {
            Some((_, root)) => root.join(DEFAULT_REPORT_PATH),
            None => {
                bail!("outside a project checkout, `instrukt eval report` requires `--out <path>`")
            }
        },
    };
    let report = eval::covering(&eval::Asked {
        home: &ctx.home,
        work: &work,
        current: current.clone(),
        computers: &args.computers,
        since: args.since,
        now: ctx.clock.now(),
        home_scope,
    })?;
    write(&out, &eval::render_html(&report))?;
    let total_windows = report
        .projects
        .iter()
        .chain(report.companies.iter())
        .chain(report.global.iter())
        .map(|p| p.windows.len())
        .sum::<usize>();
    tracing::info!(
        event = "eval_report_written",
        project = current.as_ref().map_or("none", |(slug, _)| slug.as_str()),
        path = %out.display(),
        windows = total_windows,
        "evaluation report written"
    );
    if report.is_empty() {
        ctx.out
            .line("no recorded evidence: there is nothing to compare yet")?;
    }
    for limitation in &report.limitations {
        ctx.out.line(&format!("limitation: {limitation}"))?;
    }
    for project in &report.projects {
        ctx.out.line(&format!(
            "{}: {} evaluation window{}",
            project.project,
            project.windows.len(),
            if project.windows.len() == 1 { "" } else { "s" }
        ))?;
        for limitation in &project.limitations {
            ctx.out
                .line(&format!("{}: limitation: {limitation}", project.project))?;
        }
    }
    for company in &report.companies {
        ctx.out.line(&format!(
            "company {}: {} evaluation window{}",
            company.project,
            company.windows.len(),
            if company.windows.len() == 1 { "" } else { "s" }
        ))?;
        for limitation in &company.limitations {
            ctx.out.line(&format!(
                "company {}: limitation: {limitation}",
                company.project
            ))?;
        }
    }
    if let Some(global) = &report.global {
        ctx.out.line(&format!(
            "global: {} evaluation window{}",
            global.windows.len(),
            if global.windows.len() == 1 { "" } else { "s" }
        ))?;
    }
    ctx.out.line(&format!("report: {}", out.display()))?;
    Ok(ExitCode::SUCCESS)
}

/// Writes the report to `path`, never through a link.
fn write(path: &Path, html: &str) -> anyhow::Result<()> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        bail!(
            "{} is a symbolic link; the report is written only to a file of its own",
            path.display()
        );
    }
    if let Some(parent) = path.parent() {
        instrukt_core::fsx::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    instrukt_core::fsx::atomic_write(path, html.as_bytes())
        .with_context(|| format!("cannot write the report to {}", path.display()))
}
