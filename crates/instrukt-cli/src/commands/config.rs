//! Configuration commands: `instrukt config get|patch|init|validate|schema`,
//! each addressing the project layer, the global layer (`--global`) or a
//! company home's document (`--company <name>`); `get` and `patch` also
//! address this instrukt home's agents file (`--agents`), which keeps only
//! its overrides of the shipped agent selection.

use std::io::Read as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context as _;
use instrukt_core::config::{
    self, Configuration, InitOutcome, Layer, LayerKind, Revision, parse_patch,
};
use instrukt_core::ids::ProjectSlug;
use serde_yaml_ng::Value;

use crate::context::Ctx;

#[derive(Debug, clap::Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    command: ConfigCommand,
}

impl ConfigArgs {
    /// The company named by `--company` when validating a company home.
    pub fn validated_company(&self) -> Option<&ProjectSlug> {
        match &self.command {
            ConfigCommand::Validate(args) => args.company.as_ref(),
            _ => None,
        }
    }
}

#[derive(Debug, clap::Subcommand)]
enum ConfigCommand {
    /// Print the value at a dotted path, or the whole configuration,
    /// interpolated. Reads the effective configuration (the global layer
    /// with the project layer applied) unless --global. With --agents, reads
    /// the effective agent selection literally.
    Get(GetArgs),
    /// Inspect machine-local configuration.
    Show {
        #[arg(value_parser=["agents"])]
        name: String,
    },
    /// Show what the addressed document can declare, from the types validation
    /// reads.
    Schema(SchemaArgs),
    /// Apply a merge patch (YAML mapping) to the project layer, the global
    /// layer with --global, or the agents file with --agents, if it is still
    /// at --revision.
    Patch(PatchArgs),
    /// Create the layer with the current schema version and defaults, or
    /// migrate an existing older one. With --company, also append each
    /// ignore line the home's .gitignore lacks — /secrets.env, /projects/
    /// and /.instrukt/ — keeping every other line, in a new home or an
    /// existing one.
    Init(LayerArgs),
    /// Report the layer's findings; exits non-zero when there are any. With
    /// --company, two kinds: the configuration's, among them untracked or
    /// ignored company.yaml and each local-only path the home's repository
    /// tracks or does not ignore, and the findings of rendering the home's
    /// AGENTS.md from its working tree.
    Validate(LayerArgs),
}

#[derive(Debug, clap::Args)]
struct LayerArgs {
    /// Address the global layer (~/.instrukt/instrukt.yaml).
    #[arg(long, conflicts_with = "company")]
    global: bool,
    /// Address this company home's document (<worktree>/company.yaml inside a
    /// matching linked worktree, otherwise ~/.instrukt/companies/<name>/company.yaml;
    /// `validate` also checks rendered entrypoints against that worktree, and
    /// `${NAME}` secrets always resolve from ~/.instrukt/companies/<name>/secrets.env).
    #[arg(long)]
    company: Option<ProjectSlug>,
}

#[derive(Debug, clap::Args)]
struct SchemaArgs {
    /// Dotted key path, e.g. `mcp` or `mcp_clients`.
    path: Option<String>,
    /// Describe the global layer (`~/.instrukt/instrukt.yaml`).
    #[arg(long, conflicts_with = "company")]
    global: bool,
    /// Describe a company home's document (`~/.instrukt/companies/<name>/company.yaml`).
    #[arg(long)]
    company: Option<ProjectSlug>,
    /// Render as JSON Schema.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, clap::Args)]
struct GetArgs {
    /// Dotted path, e.g. `modules.todos` or `runtime.session_id`.
    path: Option<String>,
    /// Read the global layer alone.
    #[arg(long, conflicts_with = "company")]
    global: bool,
    /// Read this company home's document alone (<worktree>/company.yaml inside
    /// a matching linked worktree, otherwise ~/.instrukt/companies/<name>/company.yaml;
    /// `${NAME}` secrets always resolve from ~/.instrukt/companies/<name>/secrets.env).
    #[arg(long)]
    company: Option<ProjectSlug>,
    /// Read the effective agent selection — the shipped defaults with the
    /// overrides in this instrukt home's agents file — as literal data.
    #[arg(long, conflicts_with_all = ["global", "company"])]
    agents: bool,
    /// Render as JSON.
    #[arg(long)]
    json: bool,
    /// Print the addressed layer's current revision instead of a value.
    #[arg(long, conflicts_with_all = ["path", "json"])]
    revision: bool,
}

#[derive(Debug, clap::Args)]
struct PatchArgs {
    /// The revision the patch was made from (`config get --revision`).
    #[arg(long)]
    revision: String,
    /// Patch the global layer.
    #[arg(long, conflicts_with = "company")]
    global: bool,
    /// Patch this company home's document (<worktree>/company.yaml inside a
    /// matching linked worktree, otherwise ~/.instrukt/companies/<name>/company.yaml;
    /// `${NAME}` secrets always resolve from ~/.instrukt/companies/<name>/secrets.env).
    #[arg(long)]
    company: Option<ProjectSlug>,
    /// Patch this instrukt home's agents file; it keeps only your overrides of
    /// the shipped agent selection.
    #[arg(long, conflicts_with_all = ["global", "company"])]
    agents: bool,
    /// The patch, inline. Without --yaml or --from-file it is read from
    /// standard input.
    #[arg(long, conflicts_with = "from_file", allow_hyphen_values = true)]
    yaml: Option<String>,
    /// Read the patch from this file.
    #[arg(long)]
    from_file: Option<PathBuf>,
}

pub fn run(args: ConfigArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    match args.command {
        ConfigCommand::Get(args) => get(args, ctx),
        ConfigCommand::Show { name: _ } => {
            let mut agents = config::Agents::load(&ctx.home)?;
            for entry in agents.roles.values_mut() {
                entry.order = entry.order.take().or_else(|| agents.default.order.clone());
                entry.tier = entry.tier.or(agents.default.tier);
            }
            let mut inspected = serde_json::to_value(&agents)?;
            for role in agents.roles.keys() {
                inspected["roles"][role]["effective_grants"] =
                    serde_json::to_value(agents.capabilities(role)?.grants)?;
            }
            inspected["default"]["effective_grants"] =
                serde_json::to_value(agents.capabilities("default")?.grants)?;
            ctx.out.json(&inspected)?;
            Ok(ExitCode::SUCCESS)
        }
        ConfigCommand::Schema(args) => schema(args, ctx),
        ConfigCommand::Patch(args) => patch(args, ctx),
        ConfigCommand::Init(args) => init(&args, ctx),
        ConfigCommand::Validate(args) => validate(&args, ctx),
    }
}

fn layer(global: bool, company: Option<&ProjectSlug>, ctx: &Ctx) -> anyhow::Result<Layer> {
    if let Some(name) = company {
        Ok(Layer::company_at(&ctx.home, name, &ctx.cwd)?)
    } else if global {
        Ok(Layer::Global)
    } else {
        Ok(Layer::project_containing(&ctx.cwd)?)
    }
}

fn schema(args: SchemaArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let kind = if args.company.is_some() {
        LayerKind::Company
    } else if args.global {
        LayerKind::Global
    } else {
        LayerKind::Project
    };
    let rendered = config::describe_schema(kind, args.path.as_deref(), args.json)?;
    ctx.out.line(&rendered)?;
    Ok(ExitCode::SUCCESS)
}

fn get(args: GetArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    if args.revision {
        let revision = if args.agents {
            config::agents_revision(&ctx.home)?
        } else {
            let layer = layer(args.global, args.company.as_ref(), ctx)?;
            config::revision(&ctx.home, &layer)?
        };
        ctx.out.line(revision.as_str())?;
        return Ok(ExitCode::SUCCESS);
    }
    let value = if args.agents {
        config::agents_value(&ctx.home, args.path.as_deref())?
    } else {
        let configuration = if let Some(name) = &args.company {
            let layer = layer(false, Some(name), ctx)?;
            Configuration::load_company_layer(&ctx.home, &layer)?
        } else if args.global {
            Configuration::load_global(&ctx.home)?
        } else {
            Configuration::load_at(&ctx.home, &ctx.cwd)?
        };
        configuration.get(args.path.as_deref(), &crate::wiring::environment(ctx)?)?
    };
    if args.json {
        ctx.out.json(&value)?;
        return Ok(ExitCode::SUCCESS);
    }
    match value {
        Value::String(text) => ctx.out.line(&text)?,
        other => {
            let text = config::render_yaml(&other).context("cannot render the value")?;
            ctx.out.text(&text)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn patch_text(args: &PatchArgs) -> anyhow::Result<String> {
    match (&args.yaml, &args.from_file) {
        (Some(text), _) => Ok(text.clone()),
        (None, Some(file)) => std::fs::read_to_string(file)
            .with_context(|| format!("cannot read the patch from {}", file.display())),
        (None, None) => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .context("cannot read the patch from standard input")?;
            Ok(text)
        }
    }
}

fn patch(args: PatchArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let expected = Revision::from_text(&args.revision);
    if args.agents {
        let patch = parse_patch(&patch_text(&args)?)?;
        config::patch_agents(&ctx.home, &expected, &patch)?;
        return Ok(ExitCode::SUCCESS);
    }
    if args.global
        && let Some(root) = instrukt_core::git::worktree_root(&ctx.cwd)?
    {
        config::migrate(&ctx.home, &Layer::Project(root))?;
    }
    let layer = layer(args.global, args.company.as_ref(), ctx)?;
    let patch = parse_patch(&patch_text(&args)?)?;
    // Readiness needs GitHub, so it is asked before the document's lock is
    // taken; the patch's revision check binds the judged document to the
    // written one.
    if let Some(repository) = config::review_switch(&ctx.home, &layer, &expected, &patch)? {
        review_readiness_finding(ctx, &layer, &repository)?.map_or(Ok(()), |finding| {
            Err(config::ConfigError::Invalid(config::Findings(vec![
                finding,
            ])))
        })?;
    }
    // Whether `github.org` names an organisation is GitHub's to answer, so
    // it too is asked before the lock; the revision check binds it.
    let accounts: &dyn instrukt_core::interfaces::GitHubAccounts = ctx.github.as_ref();
    config::admit_github_org(&ctx.home, &layer, &expected, &patch, Some(accounts))?;
    config::patch(&ctx.home, &layer, &expected, &patch)?;
    Ok(ExitCode::SUCCESS)
}

/// Work's readiness for automatic review on `repository`, as a finding at
/// `review.automatic` of `layer` when it is unmet or GitHub cannot be asked.
pub(crate) fn review_readiness_finding(
    ctx: &Ctx,
    layer: &Layer,
    repository: &str,
) -> anyhow::Result<Option<config::Finding>> {
    use instrukt_core::interfaces::{AutomaticReviewReadiness as _, ReviewReadiness};
    let message = match ctx.github.review_readiness(repository, ctx.clock.now()) {
        ReviewReadiness::Met { .. } => return Ok(None),
        ReviewReadiness::Unmet(message) => message,
        ReviewReadiness::CannotAsk(cause) => format!(
            "GitHub cannot be asked whether automatic review's identities are ready on {repository}: {cause}; nothing is decided, try again once GitHub answers"
        ),
    };
    Ok(Some(config::Finding {
        document: layer.path(&ctx.home),
        key: config::REVIEW_AUTOMATIC_KEY.to_owned(),
        kind: config::FindingKind::AutomaticReviewNotReady,
        message,
    }))
}

fn init(args: &LayerArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let layer = layer(args.global, args.company.as_ref(), ctx)?;
    let path = layer.path(&ctx.home);
    let outcome = config::init(&ctx.home, &layer, None)?;
    let what = match outcome {
        InitOutcome::Created => "created".to_owned(),
        InitOutcome::AlreadyCurrent => "already at the current schema; kept".to_owned(),
        InitOutcome::Migrated { from } => format!(
            "migrated from schema_version {from} to {}",
            layer.kind().current_schema_version()
        ),
    };
    ctx.out.line(&format!("{}: {what}", path.display()))?;
    Ok(ExitCode::SUCCESS)
}

fn validate(args: &LayerArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let layer = layer(args.global, args.company.as_ref(), ctx)?;
    let mut findings = config::validate(&ctx.home, &layer)?;
    // Readiness is asked only once nothing local stands at the setting, so
    // an unreachable GitHub never hides a local finding.
    if !findings
        .iter()
        .any(|f| f.key == config::REVIEW_AUTOMATIC_KEY)
        && let Some(repository) = config::review_target(&ctx.home, &layer)?
    {
        findings.extend(review_readiness_finding(ctx, &layer, &repository)?);
    }
    for finding in &findings {
        ctx.out.line(&finding.to_string())?;
    }
    // A company home's rendering is publication's to judge; this command
    // reports its findings beside configuration's, without repeating
    // company.yaml findings that `config::validate` already reported.
    let mut rendering = Vec::new();
    if let Some(company_dir) = layer.company_dir(&ctx.home) {
        rendering = instrukt_core::publication::company_findings(&company_dir)?
            .into_iter()
            .filter(|finding| {
                !matches!(
                    finding.kind,
                    instrukt_core::publication::RenderFindingKind::CompanyDocument { .. }
                )
            })
            .collect();
        for finding in &rendering {
            ctx.out.line(&finding.to_string())?;
        }
    }
    if args.global
        && let Ok(agents) = config::Agents::load(&ctx.home)
    {
        let index =
            instrukt_core::index::GlobalIndex::load_readable(&ctx.home)?.unwrap_or_default();
        let installed: Vec<&str> = index
            .snippets
            .iter()
            .filter(|entry| entry.taxonomy == "procedure" && entry.delivered_by.is_empty())
            .filter_map(|entry| entry.role.as_deref())
            .collect();
        let undeclared = agents.undeclared_roles(&installed);
        if !undeclared.is_empty() {
            ctx.out.line(&format!(
                "{}: roles with no installed procedure: {}",
                ctx.home.agents_file().display(),
                undeclared.join(", ")
            ))?;
        }
    }
    Ok(if findings.is_empty() && rendering.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
