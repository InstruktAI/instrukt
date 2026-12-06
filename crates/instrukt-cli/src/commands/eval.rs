//! Evaluation command: `instrukt eval report`
//! (`project/instrukt/spec/feature/work/eval-report`).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, bail};
use instrukt_core::git;
use instrukt_core::machine::MachineId;
use instrukt_todos::eval;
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
    /// Write an HTML report of delivery outcomes from the work record, by
    /// project and evaluation window, with the model a separate dimension.
    Report(ReportArgs),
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
    }
}

fn report(args: ReportArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let Some(root) = git::worktree_root(&ctx.cwd)? else {
        bail!(
            "an evaluation report reads a project's work record; run this inside its git repository"
        );
    };
    let work = Work::new(
        ctx.home.clone(),
        crate::wiring::environment(ctx)?,
        ctx.clock.shared(),
        crate::runtimes::registry(),
    );
    let project = work.project_at(&root)?;
    let report = eval::covering(&eval::Asked {
        home: &ctx.home,
        work: &work,
        current: (project.slug.clone(), root.clone()),
        computers: &args.computers,
        since: args.since,
        now: ctx.clock.now(),
    })?;
    let out = match args.out {
        Some(path) if path.is_absolute() => path,
        Some(path) => ctx.cwd.join(path),
        None => root.join(DEFAULT_REPORT_PATH),
    };
    write(&out, &eval::render_html(&report))?;
    tracing::info!(
        event = "eval_report_written",
        project = %project.slug,
        path = %out.display(),
        windows = report.projects.iter().map(|p| p.windows.len()).sum::<usize>(),
        "evaluation report written"
    );
    if report.is_empty() {
        ctx.out
            .line("no recorded work: there is nothing to compare yet")?;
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
