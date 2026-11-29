//! Docs commands: `instrukt docs validate|schema|fold|index|get|render|plugin|units|budget`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Context as _;
use instrukt_core::docs::{
    self, DomainRequest, GetRequest, IndexRequest, Taxonomy, ValidationRequest,
};
use instrukt_core::git;
use instrukt_core::ids::{ProjectSlug, TodoSlug};
use instrukt_core::publication::{
    self, PlannedFile, RepositoryView, UnitWork, UnitsOutcome, UnitsReport,
};

use crate::context::Ctx;
use crate::wiring::core_wiring;

#[derive(Debug, clap::Args)]
pub struct DocsArgs {
    #[command(subcommand)]
    command: DocsCommand,
}

#[derive(Debug, clap::Subcommand)]
enum DocsCommand {
    /// Check the repository's documentation against the snippet contract.
    ///
    /// Reads the working tree and changes nothing. Prints one line per
    /// finding (`<file>: <code>[: <value>]`), then each notice
    /// (`notice: <file>: <code>[: <value>]`), and exits non-zero while any
    /// finding remains; notices never fail the run.
    Validate(ValidateArgs),
    /// Show the sections the snippets of a folder must and may carry.
    ///
    /// For each type the folder can hold: its required and optional
    /// sections, each with what imposes it (`instrukt root rules`, or the
    /// position's `schema.yaml` and its folder key), then a skeleton to start
    /// a snippet from. Reads the working tree; the folder need not exist.
    Schema(SchemaArgs),
    /// Apply one delivery's pending documentation to the working tree.
    ///
    /// Clears the todo from `delivered_by`, replaces each live snippet with
    /// its companion (removing an empty companion together with its
    /// snippet), unwraps its planned additions and applies its planned
    /// replacements. Other todos' material is kept.
    Fold(FoldArgs),
    /// List published snippet ids with their descriptions (phase 1).
    ///
    /// Shows `general`, every published domain and the snippets of the
    /// project the working directory belongs to. Each filter only narrows.
    /// A listing naming a position opens with its source: its folder in the
    /// checkout it was published from, the published commit and the
    /// remote. Pending snippets are flagged `(delivered by: …)`, live
    /// snippets with pending changes `(superseded by: …)`.
    Index(IndexArgs),
    /// Read snippets through the read pipeline (phase 2).
    ///
    /// Prints each snippet's header (naming its source file) and body, with
    /// configured values resolved for this session. Names the required
    /// reads it did not load; `--closure` loads them with one snippet
    /// instead. `--domain <x>` reads what a domain shows: its index's
    /// snippets in full with their closures, its listed snippets and its
    /// triggered procedures. Exits non-zero when an id or domain is unknown
    /// or a configured value cannot be resolved.
    Get(GetArgs),
    /// Render the repository's root `AGENTS.md` from its working tree.
    ///
    /// The root `AGENTS.md` is rendered from the repository's entry index —
    /// `docs/project/index.yaml` in a project, `docs/index.yaml` in a company
    /// home — and what the working tree holds, nothing else: no home,
    /// publication or configuration is read, so a fresh clone and the binary
    /// are enough. Writes the rendering when it differs, removes each
    /// `AGENTS.md` instrukt rendered that is no longer rendered (any below
    /// the root, and the root's where no entry index exists), and prints one
    /// line per file changed, then each finding and each notice. A finding
    /// leaves its file as it is and fails the run. Stages nothing.
    ///
    /// With `--check`, writes nothing: prints the root file when it differs
    /// from its rendering or is missing, each rendering no longer rendered
    /// and each finding, and exits non-zero when it prints any.
    ///
    /// With `--plugin`, renders the repository's whole agent material as one
    /// operation: the entrypoints and, in a company's repository, the
    /// company's plugin as `instrukt docs plugin` renders it; with `--check`
    /// too, it writes nothing and names each differing or missing file of
    /// either, each file a rendering would remove and each finding.
    Render(RenderArgs),
    /// Render the company's Claude plugin from the repository's working tree.
    ///
    /// The company's skill `skills/<key>/` is rendered from the company
    /// index `docs/index.yaml`, the documents it selects, the company
    /// identity the repository's committed `instrukt.yaml` declares (its
    /// `project: company-<key>` and `company_name`) and what the working
    /// tree holds, nothing else: no home, publication or configuration of
    /// the computer is read, so a fresh clone and the binary are enough. A
    /// repository without a company identity is refused with that finding. Writes each file of the skill whose content
    /// differs, removes each file under `skills/<key>/` that the rendering
    /// does not hold, sets the plugin's entry, which is its manifest, in
    /// `.claude-plugin/marketplace.json`, creating the catalog where there
    /// is none, then prints the plugin's version and one line per file
    /// changed. The version is kept when the rendering equals what the
    /// folder holds and its last number is raised otherwise. A finding
    /// leaves every file as it is and fails the run. Stages nothing.
    ///
    /// With `--check`, writes nothing: prints each file that differs from
    /// the rendering or is missing, each file a rendering would remove and
    /// each finding, and exits non-zero when it prints any.
    ///
    /// With `--validate`, writes nothing and compares no file: prints each
    /// finding and exits non-zero only when there is one, so a branch whose
    /// plugin is behind its documents passes.
    Plugin(PluginArgs),
    /// Render every skill of the repository from its working tree: CI
    /// plumbing, hidden from help.
    ///
    /// Renders each skill-enabled domain position and, in a company's
    /// repository, the company's skill into `skills/<name>/`, sets each
    /// managed entry of `.claude-plugin/marketplace.json`, and removes the
    /// folder and entry of a present domain whose index turns skill
    /// publication off. Stages and commits nothing. With `--check`, writes
    /// nothing and names each file a rendering would change; with
    /// `--validate`, writes nothing, compares no file and reports each
    /// finding.
    #[command(hide = true)]
    Skills(SkillsArgs),
    /// Report which compressed units of the repository need writing.
    ///
    /// Reads the working tree alone — no home, publication, configuration,
    /// database or network, so a fresh clone and the binary are enough — and
    /// writes nothing. Names each source in compression scope whose
    /// unit under `docs/_compressed/` is stale or missing, with the source's
    /// canonical id or company document path, its file, where its unit
    /// belongs and the `source_sha256` a renewed unit declares; each
    /// orphaned unit; and each finding that keeps a unit from standing in
    /// for its source.
    ///
    /// Exits 0 when there is nothing to compress, 3 when it names only
    /// stale, missing or orphaned units, and 1 when it names a finding.
    ///
    /// With `--target <slug>`, each source is read as that todo will deliver
    /// it, its pending documentation in the checkout applied.
    ///
    /// With `--json`, prints one object: `outcome` (`nothing-to-compress`,
    /// `work` or `findings`); `stale` and `missing`, each a list of
    /// `{source, file, unit, source_sha256}`; `orphaned`, a list of
    /// `{unit}`; and `findings`, a list of `{finding, path, detail}`, where
    /// `finding` is one of `unreadable`, `link`, `reserved-folder`,
    /// `forbidden-directive`, `configured-values` and `references`.
    Units(UnitsArgs),
    /// Measure capped runtime entrypoints from this checkout alone.
    ///
    /// Uses project defaults with no machine layer, runtime session, home or
    /// network, and writes nothing. Reports byte sizes and declared caps;
    /// structural or configuration findings suppress invalid measurements.
    /// Exits non-zero for any finding or cap overrun, independently of units,
    /// validation and rendering. With --json, prints the complete report.
    Budget(BudgetArgs),
}

#[derive(Debug, clap::Args)]
struct BudgetArgs {
    /// Print the report as one JSON object.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct UnitsArgs {
    /// Print the report as one JSON object.
    #[arg(long)]
    json: bool,
    /// Read each source as this todo will deliver it.
    #[arg(long, value_name = "SLUG")]
    target: Option<TodoSlug>,
}

#[derive(Debug, clap::Args)]
struct PluginArgs {
    /// Write nothing; report each file a rendering would change and each
    /// finding.
    #[arg(long, conflicts_with = "validate")]
    check: bool,
    /// Write nothing and compare no file; report each finding.
    #[arg(long)]
    validate: bool,
}

#[derive(Debug, clap::Args)]
struct SkillsArgs {
    /// Write nothing; report each file a rendering would change and each
    /// finding.
    #[arg(long, conflicts_with = "validate")]
    check: bool,
    /// Write nothing and compare no file; report each finding.
    #[arg(long)]
    validate: bool,
}

#[derive(Debug, clap::Args)]
struct RenderArgs {
    /// Write nothing; report what a render would change and what it finds.
    #[arg(long)]
    check: bool,
    /// Render the whole agent material: the entrypoints and, in a company's
    /// repository, the company's plugin.
    #[arg(long)]
    plugin: bool,
}

#[derive(Debug, clap::Args)]
struct IndexArgs {
    /// Only snippets of this published domain (`general` included);
    /// repeatable.
    #[arg(long = "domain", value_name = "DOMAIN")]
    domains: Vec<String>,
    /// Only these taxonomy types: principle, concept, policy, procedure,
    /// design, spec, adr (comma-separated).
    #[arg(long, value_delimiter = ',', value_name = "TYPE", value_parser = taxonomy)]
    areas: Vec<Taxonomy>,
    /// Only snippets this todo delivers or has pending changes for.
    #[arg(long, value_name = "SLUG")]
    target: Option<TodoSlug>,
    /// Only this project's local snippets.
    #[arg(long, value_name = "SLUG")]
    project: Option<ProjectSlug>,
}

#[derive(Debug, clap::Args)]
struct GetArgs {
    /// Snippet ids, as `instrukt docs index` lists them.
    #[arg(required_unless_present = "domain", value_name = "ID")]
    ids: Vec<String>,
    /// Read one delivered snippet with every transitive required read and
    /// what the domains they name show in full, in one pass.
    #[arg(long, conflicts_with = "target")]
    closure: bool,
    /// Read the documentation as this todo will deliver it.
    #[arg(long, value_name = "SLUG")]
    target: Option<TodoSlug>,
    /// Read what a domain (`general` included) shows, as its index renders
    /// it; takes no ids.
    #[arg(long, value_name = "DOMAIN", conflicts_with_all = ["ids", "closure", "target"])]
    domain: Option<String>,
}

fn taxonomy(value: &str) -> Result<Taxonomy, String> {
    Taxonomy::from_dir(value).ok_or_else(|| {
        let valid: Vec<&str> = Taxonomy::ALL.iter().map(|t| t.dir()).collect();
        format!("expected one of {}", valid.join(", "))
    })
}

#[derive(Debug, clap::Args)]
struct ValidateArgs {
    /// Files or directories to validate, with the cross-snippet checks they
    /// take part in; the whole `docs/` when omitted.
    paths: Vec<PathBuf>,
    /// Print the findings as a JSON list.
    #[arg(long)]
    json: bool,
    /// Skip checking whether pending-doc slugs name existing todos; pending
    /// slugs are still checked for form, alongside marker structure, workflow
    /// roles and all other structural rules.
    #[arg(long)]
    no_todo_lookup: bool,
}

#[derive(Debug, clap::Args)]
struct SchemaArgs {
    /// A folder inside `docs/general/`, `docs/domain/<domain>/` or
    /// `docs/project/`.
    folder: PathBuf,
}

#[derive(Debug, clap::Args)]
struct FoldArgs {
    /// The delivering todo's slug.
    slug: TodoSlug,
}

pub fn run(args: DocsArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    match args.command {
        DocsCommand::Validate(args) => validate(args, ctx),
        DocsCommand::Schema(args) => schema(args, ctx),
        DocsCommand::Fold(args) => fold(args, ctx),
        DocsCommand::Index(args) => index(args, ctx),
        DocsCommand::Get(args) => get(args, ctx),
        DocsCommand::Render(args) => render(&args, ctx),
        DocsCommand::Plugin(args) => plugin(&args, ctx),
        DocsCommand::Skills(args) => skills(&args, ctx),
        DocsCommand::Units(args) => units(&args, ctx),
        DocsCommand::Budget(args) => budget(&args, ctx),
    }
}

fn budget(args: &BudgetArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let root = git::worktree_root(&ctx.cwd)?.unwrap_or_else(|| ctx.cwd.clone());
    let report = publication::check_budget(&root)?;
    if args.json {
        ctx.out.json(&serde_json::json!({
            "passed": report.passed(),
            "entrypoints": report.entrypoints.iter().map(|entry| serde_json::json!({
                "runtime": entry.runtime,
                "bytes": entry.bytes,
                "cap": entry.cap,
                "over_budget": entry.over_budget(),
            })).collect::<Vec<_>>(),
            "findings": report.findings.iter().map(|finding| serde_json::json!({
                "runtime": finding.runtime,
                "path": finding.path,
                "finding": finding.kind.code(),
                "detail": finding.kind.detail(),
            })).collect::<Vec<_>>(),
        }))?;
    } else {
        for entry in &report.entrypoints {
            let status = if entry.over_budget() {
                "over budget"
            } else {
                "fits"
            };
            ctx.out.line(&format!(
                "{}: {} B / {} B ({status})",
                entry.runtime, entry.bytes, entry.cap
            ))?;
        }
        for finding in &report.findings {
            let runtime = finding
                .runtime
                .as_ref()
                .map(|runtime| format!("{runtime}: "))
                .unwrap_or_default();
            ctx.out.line(&format!(
                "{runtime}{}: {}: {}",
                finding.path,
                finding.kind.code(),
                finding.kind.detail()
            ))?;
        }
        if report.entrypoints.is_empty() && report.findings.is_empty() {
            ctx.out.line("No capped runtime entrypoints.")?;
        }
    }
    Ok(if report.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The exit status of an inspection that names work and no finding.
const UNITS_WORK: u8 = 3;

/// Reports the state of the repository's compressed units from its working
/// tree.
fn units(args: &UnitsArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let root = git::worktree_root(&ctx.cwd)?.unwrap_or_else(|| ctx.cwd.clone());
    let report = publication::inspect_units(&root, args.target.as_ref())?;
    if args.json {
        ctx.out.json(&units_json(&report))?;
    } else {
        for line in units_lines(&report) {
            ctx.out.line(&line)?;
        }
    }
    Ok(units_exit(report.outcome()))
}

/// The exit status an inspection's outcome comes to.
fn units_exit(outcome: UnitsOutcome) -> ExitCode {
    match outcome {
        UnitsOutcome::NothingToCompress => ExitCode::SUCCESS,
        UnitsOutcome::Work => ExitCode::from(UNITS_WORK),
        UnitsOutcome::Findings => ExitCode::FAILURE,
    }
}

/// The inspection's text report: one line per stale, missing and orphaned
/// unit and per finding, or the one line saying there is nothing to
/// compress.
fn units_lines(report: &UnitsReport) -> Vec<String> {
    let work = |state: &str, verb: &str, work: &UnitWork| {
        format!(
            "{state}: {} ({}): {verb} {} declaring source_sha256 {}",
            work.source, work.file, work.unit, work.source_sha256
        )
    };
    let mut lines: Vec<String> = report
        .stale
        .iter()
        .map(|item| work("stale", "renew", item))
        .chain(report.missing.iter().map(|item| work("missing", "write", item)))
        .chain(report.orphaned.iter().map(|unit| {
            format!(
                "orphaned: {unit}: its source no longer exists or no entrypoint index inlines it; remove it"
            )
        }))
        .chain(
            report
                .findings
                .iter()
                .map(|finding| format!("finding: {finding}")),
        )
        .collect();
    if lines.is_empty() {
        lines.push("nothing to compress: every inlined source has a current unit".to_owned());
    }
    lines
}

/// The inspection's report as `--json` prints it.
fn units_json(report: &UnitsReport) -> serde_json::Value {
    let outcome = match report.outcome() {
        UnitsOutcome::NothingToCompress => "nothing-to-compress",
        UnitsOutcome::Work => "work",
        UnitsOutcome::Findings => "findings",
    };
    let work = |items: &[UnitWork]| -> Vec<serde_json::Value> {
        items
            .iter()
            .map(|item| {
                serde_json::json!({
                    "source": item.source,
                    "file": item.file,
                    "unit": item.unit,
                    "source_sha256": item.source_sha256,
                })
            })
            .collect()
    };
    serde_json::json!({
        "outcome": outcome,
        "stale": work(&report.stale),
        "missing": work(&report.missing),
        "orphaned": report
            .orphaned
            .iter()
            .map(|unit| serde_json::json!({ "unit": unit }))
            .collect::<Vec<_>>(),
        "findings": report
            .findings
            .iter()
            .map(|finding| serde_json::json!({
                "finding": finding.kind.code(),
                "path": finding.path,
                "detail": finding.kind.detail(),
            }))
            .collect::<Vec<_>>(),
    })
}

/// Renders the repository's committed entrypoints from its working tree,
/// or with `--check` reports what that would change.
fn render(args: &RenderArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let root = git::worktree_root(&ctx.cwd)?.unwrap_or_else(|| ctx.cwd.clone());
    if args.plugin {
        return render_agent_material(&root, args.check, ctx);
    }
    let plan = publication::render_repository(RepositoryView::WorkingTree(&root))?;
    let mut failed = !plan.findings.is_empty();
    if args.check {
        for line in check_lines(&plan.writes, &plan.removals, "instrukt docs render") {
            ctx.out.line(&line)?;
            failed = true;
        }
    } else {
        let removed: Vec<&Path> = plan.removals.iter().map(PathBuf::as_path).collect();
        for path in publication::write_rendering(&root, &plan)? {
            let what = if removed.contains(&path.as_path()) {
                "removed"
            } else {
                "written"
            };
            ctx.out.line(&format!("{}: {what}", path.display()))?;
        }
    }
    for finding in &plan.findings {
        ctx.out.line(&finding.to_string())?;
    }
    if !args.check {
        for notice in &plan.notices {
            ctx.out.line(&format!("notice: {notice}"))?;
        }
    }
    Ok(if !failed {
        ExitCode::SUCCESS
    } else if args.check {
        ExitCode::FAILURE
    } else {
        crate::output::could_not(
            "the findings above leave their files as they were; fix them and run `instrukt docs render` again",
        )
    })
}

/// Renders the repository's whole agent material from the working tree
/// (`instrukt docs render --plugin`), or with `check` reports what that
/// would change: the entrypoints' lines, then the plugin's, then every
/// finding.
fn render_agent_material(root: &Path, check: bool, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let material = publication::plan_agent_material(root)?;
    let failed = material.has_findings();
    let mut differs = false;
    if check {
        let mut lines = check_lines(
            &material.entrypoints.writes,
            &material.entrypoints.removals,
            "instrukt docs render --plugin",
        );
        if let Some(plugin) = &material.plugin {
            let (writes, removals) = plugin.drift.as_ref().map_or((&[][..], &[][..]), |drift| {
                (drift.writes.as_slice(), drift.removals.as_slice())
            });
            lines.extend(check_lines(
                writes.iter().chain(&plugin.catalog),
                removals,
                "instrukt docs render --plugin",
            ));
        }
        for line in lines {
            ctx.out.line(&line)?;
            differs = true;
        }
    } else {
        let mut removed: Vec<&Path> = material
            .entrypoints
            .removals
            .iter()
            .map(PathBuf::as_path)
            .collect();
        if let Some(drift) = material.plugin.as_ref().and_then(|p| p.drift.as_ref()) {
            removed.extend(drift.removals.iter().map(PathBuf::as_path));
        }
        for path in publication::write_agent_material(root, &material)? {
            let what = if removed.contains(&path.as_path()) {
                "removed"
            } else {
                "written"
            };
            ctx.out.line(&format!("{}: {what}", path.display()))?;
        }
    }
    for finding in &material.entrypoints.findings {
        ctx.out.line(&finding.to_string())?;
    }
    if let Some(plugin) = &material.plugin {
        for finding in &plugin.findings {
            ctx.out.line(&finding.to_string())?;
        }
    }
    if !check {
        for notice in &material.entrypoints.notices {
            ctx.out.line(&format!("notice: {notice}"))?;
        }
    }
    Ok(if !failed && !differs {
        ExitCode::SUCCESS
    } else if check {
        ExitCode::FAILURE
    } else {
        crate::output::could_not(
            "the findings above leave their files as they were; fix them and run `instrukt docs render --plugin` again",
        )
    })
}

/// Renders the company's plugin from the working tree, or with `--check`
/// reports what that would change, or with `--validate` reports only what
/// it finds.
fn plugin(args: &PluginArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let root = git::worktree_root(&ctx.cwd)?.unwrap_or_else(|| ctx.cwd.clone());
    if args.validate {
        let findings = publication::validate_plugin(&root)?;
        for finding in &findings {
            ctx.out.line(&finding.to_string())?;
        }
        return Ok(if findings.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    let plan = publication::plan_plugin(&root)?;
    let mut failed = !plan.findings.is_empty();
    if args.check {
        // What differs is named wherever it is known, findings or not: the
        // plugin's files with its drift, the catalog with its entry.
        let (writes, removals) = plan.drift.as_ref().map_or((&[][..], &[][..]), |drift| {
            (drift.writes.as_slice(), drift.removals.as_slice())
        });
        let writes = writes.iter().chain(&plan.catalog);
        for line in check_lines(writes, removals, "instrukt docs plugin") {
            ctx.out.line(&line)?;
            failed = true;
        }
    } else if let Some(drift) = plan.drift.as_ref().filter(|_| !failed) {
        if let Some(folder) = &plan.folder {
            ctx.out
                .line(&format!("{}: version {}", folder.display(), drift.version))?;
        }
        let removed: Vec<&Path> = drift.removals.iter().map(PathBuf::as_path).collect();
        for path in publication::write_plugin(&root, &plan)? {
            let what = if removed.contains(&path.as_path()) {
                "removed"
            } else {
                "written"
            };
            ctx.out.line(&format!("{}: {what}", path.display()))?;
        }
    }
    for finding in &plan.findings {
        ctx.out.line(&finding.to_string())?;
    }
    Ok(if !failed {
        ExitCode::SUCCESS
    } else if args.check {
        ExitCode::FAILURE
    } else {
        crate::output::could_not(
            "the findings above left the plugin and its catalog as they were; fix them and run `instrukt docs plugin` again",
        )
    })
}

/// Renders every skill of the repository from its working tree (the hidden
/// CI plumbing `instrukt docs skills`), or with `--check` reports what that
/// would change, or with `--validate` reports only what it finds. A failure
/// part-way through writing reports each completed effect, then the failing
/// path and cause, and fails.
fn skills(args: &SkillsArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    const COMMAND: &str = "instrukt docs skills";
    let root = git::worktree_root(&ctx.cwd)?.unwrap_or_else(|| ctx.cwd.clone());
    let plan = publication::plan_skills(&root)?;
    let mut failed = !plan.findings.is_empty();
    if args.check {
        for skill in &plan.skills {
            for line in check_lines(&skill.writes, &skill.removals, COMMAND) {
                ctx.out.line(&line)?;
                failed = true;
            }
        }
        for line in check_lines(&plan.catalog, &[], COMMAND) {
            ctx.out.line(&line)?;
            failed = true;
        }
    } else if !args.validate && !failed {
        for skill in &plan.skills {
            if let Some(version) = &skill.version {
                ctx.out
                    .line(&format!("skills/{}: version {version}", skill.name))?;
            }
        }
        let (effects, failure) = match publication::write_skills(&root, &plan) {
            Ok(effects) => (effects, None),
            Err(failure) => (failure.completed.clone(), Some(failure)),
        };
        for effect in &effects {
            let what = match effect {
                publication::SkillEffect::Written(_) => "written",
                publication::SkillEffect::Removed(_) => "removed",
            };
            ctx.out
                .line(&format!("{}: {what}", effect.path().display()))?;
        }
        if let Some(failure) = failure {
            return Ok(crate::output::could_not(&format!(
                "{}; the files listed above were changed before it, and a rerun plans from what the tree now holds",
                failure.error
            )));
        }
    }
    for finding in &plan.findings {
        ctx.out.line(&finding.to_string())?;
    }
    Ok(if !failed {
        ExitCode::SUCCESS
    } else if args.check || args.validate {
        ExitCode::FAILURE
    } else {
        crate::output::could_not(&format!(
            "the findings above left every skill and the catalog as they were; fix them and run `{COMMAND}` again"
        ))
    })
}

/// One line per file whose content differs from its rendering or is
/// missing, and per file no longer rendered, each naming `command`, which
/// writes or removes it.
fn check_lines<'a>(
    writes: impl IntoIterator<Item = &'a PlannedFile>,
    removals: &[PathBuf],
    command: &str,
) -> Vec<String> {
    let mut lines = Vec::new();
    for file in writes.into_iter().filter(|file| file.differs()) {
        let what = if file.current.is_some() {
            format!("differs from its rendering; `{command}` writes it")
        } else {
            format!("missing; `{command}` writes it")
        };
        lines.push(format!("{}: {what}", file.path.display()));
    }
    for path in removals {
        lines.push(format!(
            "{}: no longer rendered; `{command}` removes it",
            path.display()
        ));
    }
    lines
}

fn index(args: IndexArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let listing = docs::index(&IndexRequest {
        home: &ctx.home,
        cwd: &ctx.cwd,
        domains: &args.domains,
        areas: &args.areas,
        target: args.target.as_ref(),
        project: args.project.as_ref(),
    })?;
    ctx.out.text(&listing)?;
    Ok(ExitCode::SUCCESS)
}

fn get(args: GetArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let reading = match &args.domain {
        Some(domain) => docs::get_domain(&DomainRequest {
            env: &crate::wiring::environment(ctx)?,
            home: &ctx.home,
            cwd: &ctx.cwd,
            domain,
        })?,
        None => docs::get(&GetRequest {
            env: &crate::wiring::environment(ctx)?,
            home: &ctx.home,
            cwd: &ctx.cwd,
            ids: &args.ids,
            closure: args.closure,
            target: args.target.as_ref(),
        })?,
    };
    ctx.out.text(&reading.text)?;
    Ok(if reading.unresolved {
        crate::output::could_not(
            "a configured value in what was asked could not be resolved; the output says where",
        )
    } else {
        ExitCode::SUCCESS
    })
}

fn repo_root(cwd: &Path) -> anyhow::Result<PathBuf> {
    git::worktree_root(cwd)?
        .with_context(|| format!("{} is not inside a git repository", cwd.display()))
}

fn validate(args: ValidateArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let root = repo_root(&ctx.cwd)?;
    let paths: Vec<PathBuf> = args.paths.iter().map(|p| ctx.cwd.join(p)).collect();
    let mut wiring = core_wiring(ctx)?;
    if args.no_todo_lookup {
        wiring.todo_existence = None;
    }
    let request = ValidationRequest {
        repo_root: &root,
        home: &ctx.home,
        paths: &paths,
        wiring: &wiring,
    };
    let mut validation = docs::validate(&request)?;
    let inputs = publication::standalone_inputs(&root)?;
    let values = instrukt_core::config::SkillValues::shipped()?;
    let mut skill_findings = inputs.findings;
    for body in &inputs.bodies {
        if let Err(findings) = docs::admit_standalone(&docs::StandaloneRequest {
            body,
            values: &values,
        }) {
            skill_findings.extend(findings);
        }
    }
    validation.include_findings(&request, skill_findings)?;
    let findings = &validation.findings;
    if args.json {
        // The findings are the JSON list; notices go to stderr, apart.
        ctx.out.json(findings)?;
        for notice in &validation.notices {
            eprintln!("notice: {notice}");
        }
    } else {
        for finding in findings {
            ctx.out.line(&finding.to_string())?;
        }
        for notice in &validation.notices {
            ctx.out.line(&format!("notice: {notice}"))?;
        }
    }
    Ok(if findings.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn schema(args: SchemaArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let root = repo_root(&ctx.cwd)?;
    let folder = docs::schema(&root, &ctx.cwd, &args.folder)?;
    if !folder.findings.is_empty() {
        for finding in &folder.findings {
            ctx.out.line(&finding.to_string())?;
        }
        return Ok(crate::output::could_not(
            "the folder's schema cannot be shown until the findings above are fixed",
        ));
    }
    let mut text = String::new();
    for (index, effective) in folder.types.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        text.push_str(&schema_text(&folder.folder, effective));
    }
    ctx.out.text(&text)?;
    Ok(ExitCode::SUCCESS)
}

/// One type's effective schema at `folder`: its sections with what imposes
/// each, then a skeleton.
fn schema_text(folder: &str, effective: &docs::EffectiveSchema) -> String {
    let taxonomy = effective.taxonomy;
    let width = effective
        .required
        .iter()
        .chain(&effective.optional)
        .map(|s| s.title.chars().count())
        .max()
        .unwrap_or(0);
    let list = |sections: &[docs::SchemaSection]| -> String {
        sections
            .iter()
            .map(|s| format!("  {:<width$}  {}\n", s.title, s.imposed_by))
            .collect()
    };
    let headings: String = effective
        .required
        .iter()
        .map(|s| format!("\n## {}\n", s.title))
        .collect();
    format!(
        "{folder}: {taxonomy}\n\nRequired sections:\n{}\nOptional sections:\n{}\n\
         Skeleton:\n\n---\ndescription: <one line saying what this {taxonomy} is about>\n---\n\n\
         # <Title> — {}\n{headings}",
        list(&effective.required),
        list(&effective.optional),
        taxonomy.title_suffix(),
    )
}

fn fold(args: FoldArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let root = repo_root(&ctx.cwd)?;
    docs::fold(&root, &args.slug)?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::publication::{UnitFinding, UnitFindingKind};

    #[test]
    fn an_inspection_naming_a_finding_fails_whatever_work_it_also_names() {
        let report = UnitsReport {
            stale: vec![UnitWork {
                source: "general/policy/alpha".to_owned(),
                file: "docs/general/policy/alpha.md".to_owned(),
                unit: "docs/_compressed/general/policy/alpha.md".to_owned(),
                source_sha256: "0".repeat(64),
            }],
            findings: vec![UnitFinding {
                path: "docs/_compressed/general/policy/beta.md".to_owned(),
                kind: UnitFindingKind::ForbiddenDirective {
                    directive: "@exec: true".to_owned(),
                },
            }],
            ..UnitsReport::default()
        };
        assert_eq!(units_exit(report.outcome()), ExitCode::FAILURE);
        insta::assert_snapshot!(units_lines(&report).join("\n"));
    }
}
