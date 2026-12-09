//! Argument and output translation for the workspace-owned envelope.

use std::{path::Path, process::ExitCode};

use clap::{
    Args, Subcommand,
    builder::{PossibleValuesParser, TypedValueParser},
};
use instrukt_core::{
    ids::{ProjectSlug, SnippetId, WorkspaceSlug},
    workspace::{
        self, Change, Diagnostic, ExtractionOrigin, FileKind, Inspection, Record, Scope,
        SourceStatusEntry, Status, StatusFilter, Transition, Workspaces,
    },
};

use crate::{context::Ctx, output::Output};

#[derive(Debug, Args)]
pub struct WorkspaceArgs {
    #[command(subcommand)]
    command: WorkspaceCommand,
}

#[derive(Debug, Subcommand)]
enum WorkspaceCommand {
    /// Join existing work unchanged, or create it with a title and summary.
    Init(InitArgs),
    /// Update only structured metadata; archive without moving the workspace.
    Update(UpdateArgs),
    /// Record an extraction or external repository read without changing prose.
    Record(RecordArgs),
    /// Inspect metadata, absolute location, files and source record without changing state.
    Show(Target),
    /// List one scope with its live tag cloud; never list external clones.
    List(ListArgs),
    /// Retain a removed workspace for recovery and report how to restore it.
    Rm(Target),
    /// Restore retained work to its vacant original address.
    Restore(Target),
}

#[derive(Debug, Args)]
struct Selection {
    /// Select only global workspaces.
    #[arg(long, conflicts_with = "project")]
    global: bool,
    /// Select only this project; otherwise use the invoking repository's project.
    #[arg(long, value_name = "SLUG")]
    project: Option<ProjectSlug>,
}

#[derive(Debug, Args)]
struct Target {
    slug: WorkspaceSlug,
    #[command(flatten)]
    selection: Selection,
}

#[derive(Debug, Args)]
struct InitArgs {
    #[command(flatten)]
    target: Target,
    /// Required when creating; ignored when joining existing work.
    #[arg(long)]
    title: Option<String>,
    /// Required when creating; ignored when joining existing work.
    #[arg(long)]
    summary: Option<String>,
    #[arg(long = "tag", value_name = "TAG")]
    tags: Vec<String>,
    #[arg(long = "repo", value_name = "HOST/OWNER/REPO")]
    repos: Vec<String>,
}

#[derive(Debug, Args)]
struct UpdateArgs {
    #[command(flatten)]
    target: Target,
    #[arg(long)]
    title: Option<String>,
    #[arg(long)]
    summary: Option<String>,
    #[arg(long, value_parser = status_parser())]
    status: Option<Status>,
    #[arg(long = "tag", value_name = "TAG")]
    tags: Vec<String>,
    #[arg(long = "untag", value_name = "TAG")]
    untags: Vec<String>,
    #[arg(long = "repo", value_name = "HOST/OWNER/REPO")]
    repos: Vec<String>,
    #[arg(long = "unrepo", value_name = "HOST/OWNER/REPO")]
    unrepos: Vec<String>,
}

#[derive(Debug, Args)]
#[command(group(
    clap::ArgGroup::new("source")
        .required(true)
        .args(["note", "repo"]),
))]
struct RecordArgs {
    #[command(flatten)]
    target: Target,
    /// Workspace-relative path to the note extracted from.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["repo", "revision"])]
    note: Option<String>,
    /// External repository reference (<host>/<owner>/<repo>) read for this workspace.
    #[arg(long, value_name = "HOST/OWNER/REPO", requires = "revision")]
    repo: Option<String>,
    /// Full commit revision read in --repo (40 or 64 lowercase hex characters).
    #[arg(long, value_name = "REV", requires = "repo")]
    revision: Option<String>,
    /// Canonical snippet identity produced by this source (repeatable; omit if none).
    #[arg(long = "produced", value_name = "ID")]
    produced: Vec<SnippetId>,
}

#[derive(Debug, Args)]
struct ListArgs {
    #[command(flatten)]
    selection: Selection,
    #[arg(long, default_value_t, value_parser = filter_parser())]
    status: StatusFilter,
    #[arg(long)]
    tag: Option<String>,
    #[arg(long, value_name = "HOST/OWNER/REPO")]
    repo: Option<String>,
    #[arg(long)]
    json: bool,
}

fn status_parser() -> impl TypedValueParser<Value = Status> {
    PossibleValuesParser::new(Status::ALL.iter().map(|status| status.name()))
        .try_map(|value| value.parse::<Status>())
}
fn filter_parser() -> impl TypedValueParser<Value = StatusFilter> {
    PossibleValuesParser::new(StatusFilter::ALL.iter().map(|filter| filter.name()))
        .try_map(|value| value.parse::<StatusFilter>())
}

impl WorkspaceArgs {
    pub fn writes(&self) -> bool {
        !matches!(
            self.command,
            WorkspaceCommand::Show(_) | WorkspaceCommand::List(_)
        )
    }
    pub fn resolve_scope(&self, cwd: &Path) -> anyhow::Result<Scope> {
        let selection = match &self.command {
            WorkspaceCommand::Init(args) => &args.target.selection,
            WorkspaceCommand::Update(args) => &args.target.selection,
            WorkspaceCommand::Record(args) => &args.target.selection,
            WorkspaceCommand::Show(target)
            | WorkspaceCommand::Rm(target)
            | WorkspaceCommand::Restore(target) => &target.selection,
            WorkspaceCommand::List(args) => &args.selection,
        };
        let explicit = if selection.global {
            Some(Scope::Global)
        } else {
            selection.project.clone().map(Scope::Project)
        };
        Ok(workspace::resolve_scope(cwd, explicit)?)
    }
}

pub fn run(args: WorkspaceArgs, scope: &Scope, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let store = Workspaces::new(&ctx.home, scope);
    let (slug, change) = match args.command {
        WorkspaceCommand::Show(target) => {
            let inspection = store.show(&target.slug)?;
            return Ok(status(render_inspection(&mut ctx.out, &inspection)?));
        }
        WorkspaceCommand::List(args) => {
            let tag = args.tag.as_deref().map(workspace::Tag::parse).transpose()?;
            let repo = args
                .repo
                .as_deref()
                .map(workspace::Repository::parse)
                .transpose()?;
            let listing = store.list(args.status, tag.as_ref(), repo.as_ref())?;
            if args.json {
                ctx.out.json(&listing)?;
            } else {
                ctx.out.line(&format!("scope: {}", listing.scope))?;
                ctx.out.line("tags:")?;
                if listing.tag_cloud.is_empty() {
                    ctx.out.line("  (none)")?;
                }
                for (tag, count) in &listing.tag_cloud {
                    ctx.out.line(&format!("  {tag}: {count}"))?;
                }
                ctx.out.line("workspaces:")?;
                if listing.workspaces.is_empty() {
                    ctx.out.line("  (none)")?;
                }
                for workspace in &listing.workspaces {
                    ctx.out.line(&format!(
                        "  {} | {} | {} | {}",
                        workspace.slug,
                        workspace.metadata.status(),
                        workspace.metadata.title(),
                        workspace.path.display()
                    ))?;
                    ctx.out
                        .line(&format!("    {}", workspace.metadata.summary()))?;
                    if !workspace.metadata.repos().is_empty() {
                        ctx.out.line(&format!(
                            "    repos: {}",
                            workspace
                                .metadata
                                .repos()
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))?;
                    }
                }
                render_diagnostics(&mut ctx.out, &listing.diagnostics)?;
            }
            return Ok(status(listing.diagnostics.is_empty()));
        }
        WorkspaceCommand::Init(args) => (
            args.target.slug,
            Change::Init(workspace::Init {
                title: args.title,
                summary: args.summary,
                tags: args.tags,
                repos: args.repos,
            }),
        ),
        WorkspaceCommand::Update(args) => (
            args.target.slug,
            Change::Update(workspace::Update {
                title: args.title,
                summary: args.summary,
                status: args.status,
                tags: args.tags,
                untags: args.untags,
                repos: args.repos,
                unrepos: args.unrepos,
            }),
        ),
        WorkspaceCommand::Record(args) => {
            let record = match (args.note, args.repo, args.revision) {
                (Some(path), None, None) => Record::Note {
                    path,
                    produced: args.produced,
                },
                (None, Some(repo), Some(revision)) => Record::RepositoryRead {
                    repo,
                    revision,
                    produced: args.produced,
                },
                _ => anyhow::bail!(
                    "workspace record requires either --note <path> or --repo <host/owner/repo> --revision <rev>"
                ),
            };
            (args.target.slug, Change::Record(record))
        }
        WorkspaceCommand::Rm(target) => (target.slug, Change::Remove),
        WorkspaceCommand::Restore(target) => (target.slug, Change::Restore),
    };
    let mutation = store.mutate(&slug, change, ctx.clock.now())?;
    tracing::info!(event = "workspace_mutated", %slug, %scope);
    if matches!(
        mutation.transition,
        Transition::Created(_)
            | Transition::Joined(_)
            | Transition::Updated(_)
            | Transition::Recorded(_)
            | Transition::Restored(_)
    ) {
        ctx.activity_ref = Some(format!("{scope}/{slug}"));
    }
    let clean = match &mutation.transition {
        Transition::Created(inspection) => {
            ctx.out.line("created")?;
            render_inspection(&mut ctx.out, inspection)?
        }
        Transition::Joined(inspection) => {
            ctx.out.line("joined")?;
            render_inspection(&mut ctx.out, inspection)?
        }
        Transition::Updated(inspection) => {
            ctx.out.line("updated")?;
            render_inspection(&mut ctx.out, inspection)?
        }
        Transition::Recorded(inspection) => {
            ctx.out.line("recorded")?;
            render_inspection(&mut ctx.out, inspection)?
        }
        Transition::Restored(inspection) => {
            ctx.out.line("restored")?;
            render_inspection(&mut ctx.out, inspection)?
        }
        Transition::Removed(removal) => {
            ctx.out.line(&format!("removed: {}", removal.slug))?;
            ctx.out
                .line(&format!("retained: {}", removal.path.display()))?;
            ctx.out.line(&format!(
                "recovery window: {} until {}",
                removal.removed_at, removal.expires_at
            ))?;
            let selector = match &removal.scope {
                Scope::Global => "--global".to_owned(),
                Scope::Project(project) => format!("--project {project}"),
            };
            ctx.out.line(&format!(
                "restore: instrukt workspace restore {} {selector}",
                removal.slug
            ))?;
            if removal.replaced_previous {
                ctx.out.line("previous retained removal replaced")?;
            }
            true
        }
    };
    let maintenance_clean = render_diagnostics(&mut ctx.out, &mutation.diagnostics)?;
    Ok(status(clean && maintenance_clean))
}

fn status(clean: bool) -> ExitCode {
    if clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn render_inspection(out: &mut Output, inspection: &Inspection) -> anyhow::Result<bool> {
    out.line(&format!("path: {}", inspection.workspace.path.display()))?;
    out.line(&format!("{}:", workspace::METADATA_FILE))?;
    out.text(&serde_yaml_ng::to_string(&inspection.workspace.metadata)?)?;
    out.line("files:")?;
    for entry in &inspection.files {
        let suffix = match entry.kind {
            FileKind::File => "",
            FileKind::Directory => "/",
            FileKind::UnsafeLink => " [unsafe link]",
            FileKind::Other => " [other]",
        };
        out.line(&format!("  {}{suffix}", entry.path.display()))?;
    }
    if !inspection.sources.is_empty() {
        out.line("sources:")?;
        for entry in &inspection.sources {
            let produced = if entry.produced().is_empty() {
                "(none)".to_owned()
            } else {
                entry
                    .produced()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            match entry {
                SourceStatusEntry::Extraction {
                    origin:
                        ExtractionOrigin::Recorded {
                            note,
                            identity,
                            handled_at,
                        },
                    status,
                    ..
                } => {
                    out.line(&format!(
                        "  extraction | {note} ({identity}) | {} | handled_at: {handled_at} | produced: {produced}",
                        status.label()
                    ))?;
                }
                SourceStatusEntry::Extraction {
                    origin: ExtractionOrigin::UnknownSource,
                    status,
                    ..
                } => {
                    out.line(&format!(
                        "  extraction | (unknown source) | {} | handled_at: unknown | produced: {produced}",
                        status.label()
                    ))?;
                }
                SourceStatusEntry::RepositoryRead {
                    repo,
                    revision,
                    handled_at,
                    ..
                } => {
                    out.line(&format!(
                        "  repository_read | {repo} @ {revision} | handled_at: {handled_at} | produced: {produced}"
                    ))?;
                }
            }
        }
    }
    render_diagnostics(out, &inspection.diagnostics)
}

fn render_diagnostics(out: &mut Output, diagnostics: &[Diagnostic]) -> anyhow::Result<bool> {
    for diagnostic in diagnostics {
        out.line(&format!(
            "unavailable: {}: {}",
            diagnostic.path.display(),
            diagnostic.reason
        ))?;
    }
    Ok(diagnostics.is_empty())
}
