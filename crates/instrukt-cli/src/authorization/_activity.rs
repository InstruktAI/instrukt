//! Governed-action classification, pointer-only subject extraction,
//! version-refusal detection, and typed error classification for CLI
//! invocations (`project/instrukt/spec/feature/work/governed-activity`).

use clap::ArgMatches;
use instrukt_core::{
    config::ConfigError,
    docs::DocsError,
    ids::ProjectSlug,
    workspace::{Error as WorkspaceError, Scope as WorkspaceScope},
};
use instrukt_todos::{
    activity::{ActionOutcome, EntryScope, GovernedAction, OutcomeCode},
    work::WorkError,
};

use super::{
    CommandDescriptor, GovernedCommand, PermissionRefused, Recorded, command_path, root_project,
};
use crate::context::Ctx;

/// Classifies a parsed CLI invocation as governed (`Some`) or write-free /
/// excluded (`None`), extracting only pointer-only identity fields.
pub fn governed_classification(
    spec: &CommandDescriptor,
    matches: &ArgMatches,
) -> Option<GovernedCommand> {
    let action = spec.governed_action()?;
    let (_, leaf) = command_path(matches);
    let subject = extract_subject(action, matches, leaf);
    let human_involved = extract_human_involved(leaf);
    Some(GovernedCommand {
        action,
        subject,
        human_involved,
    })
}

/// Populates a free-form `events alert --episode` subject only after caller
/// resolution has confirmed the caller is not a focused feedback curator.
pub fn populate_alert_subject(
    cmd: &mut GovernedCommand,
    matches: &ArgMatches,
    recorded: Option<&Recorded>,
) {
    if cmd.action != GovernedAction::EventsAlert || cmd.subject.is_some() {
        return;
    }
    if recorded.is_some_and(|(assignment, caps)| assignment.is_focused_feedback_curator(caps)) {
        return;
    }
    let (_, leaf) = command_path(matches);
    cmd.subject = raw_first(leaf, "episode");
}

fn raw_first(leaf: &ArgMatches, name: &str) -> Option<String> {
    leaf.try_get_raw(name)
        .ok()
        .flatten()
        .and_then(|mut values| values.next())
        .and_then(|value| value.to_str())
        .map(str::to_owned)
}

fn raw_all(leaf: &ArgMatches, name: &str) -> Vec<String> {
    leaf.try_get_raw(name)
        .ok()
        .flatten()
        .map(|values| {
            values
                .filter_map(|v| v.to_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Extracts ONLY the acted-on pointer identity for `action` (never argument
/// bodies, credentials, patch contents, or free-form prose).
fn extract_subject(
    action: GovernedAction,
    matches: &ArgMatches,
    leaf: &ArgMatches,
) -> Option<String> {
    use GovernedAction::*;
    match action {
        DocsGet => {
            if let Some(domain) = raw_first(leaf, "domain") {
                Some(format!("domain:{domain}"))
            } else {
                let ids = raw_all(leaf, "ids");
                (!ids.is_empty()).then(|| ids.join(","))
            }
        }
        DocsIndex => {
            let domains = raw_all(leaf, "domains");
            if !domains.is_empty() {
                Some(format!("domain:{}", domains.join(",")))
            } else if let Some(project) = raw_first(leaf, "project") {
                Some(format!("project:{project}"))
            } else {
                raw_first(leaf, "target").map(|t| format!("target:{t}"))
            }
        }
        DocsFold => raw_first(leaf, "slug"),
        WorkspaceShow | WorkspaceInit | WorkspaceUpdate | WorkspaceRecord | WorkspaceRm
        | WorkspaceRestore => raw_first(leaf, "slug"),
        WorkspaceList => {
            if leaf.try_get_one::<bool>("global").ok().flatten() == Some(&true) {
                Some("global".into())
            } else {
                raw_first(leaf, "project").map(|p| format!("project:{p}"))
            }
        }
        TodoShow | TodoCreate | TodoUpdate | TodoFreeze | TodoUnfreeze | TodoRemove
        | TodoReactivate | TodoStamp | TodoWork | TodoReply | TodoAttempt | TodoBind
        | TodoDeliver => raw_first(leaf, "todo").or_else(|| raw_first(leaf, "slug")),
        TodoArtifactsList | TodoArtifactsRead | TodoArtifactsDiff | TodoArtifactsWrite => {
            let todo = raw_first(leaf, "todo").or_else(|| raw_first(leaf, "slug"));
            let name = raw_first(leaf, "name");
            match (todo, name) {
                (Some(t), Some(n)) => Some(format!("{t}/{n}")),
                (Some(t), None) => Some(t),
                (None, Some(n)) => Some(n),
                (None, None) => None,
            }
        }
        McpCall => {
            let server = raw_first(leaf, "name");
            let tool = raw_first(leaf, "tool");
            match (server, tool) {
                (Some(s), Some(t)) => Some(format!("{s}/{t}")),
                (Some(s), None) => Some(s),
                _ => None,
            }
        }
        McpListTools | McpSignIn | McpSignOut => raw_first(leaf, "name"),
        CompanyReply
        | CompanyStatus
        | CompanyMessage
        | CompanyReact
        | CompanyScheduledList
        | CompanyMembers
        | CompanyChannels
        | CompanyRead
        | CompanyCustomerChannelShow
        | CompanyCustomerChannelEnsure
        | CompanyCustomerChannelInvite
        | CompanyCustomerChannelForget => {
            raw_first(leaf, "company").or_else(|| parent_arg(matches, "company"))
        }
        CompanyScheduledCancel => raw_first(leaf, "id"),
        ConfigGet => raw_first(leaf, "key"),
        SecretsSet | SecretsGenerate => raw_first(leaf, "key").or_else(|| raw_first(leaf, "name")),
        EvalQuery => raw_first(leaf, "lens"),
        EvalReport => raw_first(leaf, "company").or_else(|| raw_first(leaf, "project")),
        ReviewRecord | ReviewExempt | ReviewReply | ReviewOwnerApprove | ReviewShow
        | ReviewRead => raw_first(leaf, "commit")
            .or_else(|| raw_first(leaf, "pull"))
            .or_else(|| raw_first(leaf, "head")),
        EventsBind => raw_first(leaf, "procedure"),
        EventsAlert => {
            if leaf.try_get_one::<bool>("feedback_digest").ok().flatten() == Some(&true) {
                Some(instrukt_runner::standing::FEEDBACK_DIGEST_EPISODE.to_owned())
            } else {
                // Free-form alert subjects are attached only after caller
                // resolution confirms the caller is not a focused feedback
                // curator (`populate_alert_subject`).
                None
            }
        }
        EventsSchema => raw_first(leaf, "event_type").or_else(|| raw_first(leaf, "name")),
        SpecsTrace => raw_first(leaf, "id").or_else(|| raw_first(leaf, "spec")),
        SpecsReserve => raw_first(leaf, "slug"),
        BugsSuppress | BugsUnsuppress => raw_first(leaf, "id").or_else(|| raw_first(leaf, "key")),
        RepoCommit => raw_first(leaf, "todo"),
        IngressProvision | IngressRevoke => raw_first(leaf, "hostname").or_else(|| {
            let company = raw_first(leaf, "company")?;
            let zone = raw_first(leaf, "zone")?;
            Some(format!("{company}@{zone}"))
        }),
        _ => None,
    }
}

fn parent_arg(matches: &ArgMatches, name: &str) -> Option<String> {
    let mut current = matches;
    while let Some((_, sub)) = current.subcommand() {
        if let Some(val) = raw_first(current, name) {
            return Some(val);
        }
        current = sub;
    }
    raw_first(current, name)
}

fn extract_human_involved(leaf: &ArgMatches) -> Option<bool> {
    if let Some(val) = leaf.try_get_one::<bool>("human_involved").ok().flatten() {
        // Distinguish explicit presence from clap default_value_t where possible.
        if leaf.value_source("human_involved") == Some(clap::parser::ValueSource::CommandLine) {
            return Some(*val);
        }
    }
    None
}

/// Resolves the [`EntryScope`] for a governed action without performing
/// database writes or network I/O.
pub fn resolve_entry_scope(
    ctx: &Ctx,
    matches: &ArgMatches,
    workspace_scope: Option<&WorkspaceScope>,
    recorded: Option<&Recorded>,
) -> EntryScope {
    if let Some(project) = &ctx.activity_project {
        return EntryScope::Project(project.clone());
    }
    if let Some((assignment, _)) = recorded
        && let Some(company) = &assignment.company
    {
        return EntryScope::Company(company.clone());
    }
    if let Some(company_raw) = parent_arg(matches, "company")
        && let Ok(slug) = ProjectSlug::parse(&company_raw)
    {
        return EntryScope::Company(slug);
    }
    if let Some(ws) = workspace_scope {
        return match ws {
            WorkspaceScope::Project(slug) => EntryScope::Project(slug.clone()),
            WorkspaceScope::Global => EntryScope::Global,
        };
    }
    if let Some((assignment, _)) = recorded
        && let Some(project) = &assignment.project
    {
        return EntryScope::Project(project.clone());
    }
    if let Some(project_raw) = parent_arg(matches, "project")
        && let Ok(slug) = ProjectSlug::parse(&project_raw)
    {
        return EntryScope::Project(slug);
    }
    if let Ok(Some(slug)) = root_project(ctx) {
        return EntryScope::Project(slug);
    }
    // Check if cwd sits inside a hosted company home (`~/.instrukt/companies/<slug>`).
    if let Ok(rel) = ctx.cwd.strip_prefix(ctx.home.companies_dir())
        && let Some(first) = rel.components().next()
        && let Some(name) = first.as_os_str().to_str()
        && let Ok(slug) = ProjectSlug::parse(name)
    {
        return EntryScope::Company(slug);
    }
    EntryScope::Global
}

/// Whether `err` originated from any older/newer/behind schema or store
/// version refusal, regardless of intermediate `#[error(transparent)]` or
/// `anyhow::Context` wrappers.
pub fn is_version_refusal(err: &anyhow::Error) -> bool {
    err.chain()
        .any(|cause| cause.is::<instrukt_core::VersionRefusal>())
}

/// Derives `(ActionOutcome, OutcomeCode)` strictly from typed errors in
/// `err.chain()`, never from parsing message prose.
pub fn classify_error(err: &anyhow::Error) -> (ActionOutcome, OutcomeCode) {
    for cause in err.chain() {
        if let Some(refused) = cause.downcast_ref::<PermissionRefused>() {
            return (ActionOutcome::Refused, refused.code());
        }
    }
    for cause in err.chain() {
        if let Some(work) = cause.downcast_ref::<WorkError>() {
            let code = match work {
                WorkError::UnknownTodo { .. } => OutcomeCode::NotFound,
                WorkError::NoProject
                | WorkError::CodeNotOnGitHub { .. }
                | WorkError::TodosScreeningNotReady { .. } => OutcomeCode::InvalidInput,
                WorkError::Refused(_) => OutcomeCode::PhaseConflict,
                _ => continue,
            };
            return (ActionOutcome::Failed, code);
        }
        if let Some(ws) = cause.downcast_ref::<WorkspaceError>() {
            let code = match ws {
                WorkspaceError::Missing(_) | WorkspaceError::MissingRemoval(_) => {
                    OutcomeCode::NotFound
                }
                WorkspaceError::Input(_)
                | WorkspaceError::Invalid { .. }
                | WorkspaceError::ScopeRequired => OutcomeCode::InvalidInput,
                WorkspaceError::Occupied(_) | WorkspaceError::Expired(_) => {
                    OutcomeCode::ClaimConflict
                }
                _ => continue,
            };
            return (ActionOutcome::Failed, code);
        }
        if let Some(cfg) = cause.downcast_ref::<ConfigError>() {
            let code = match cfg {
                ConfigError::NoLayer { .. } | ConfigError::MissingKey { .. } => {
                    OutcomeCode::NotFound
                }
                ConfigError::RevisionMismatch { .. } => OutcomeCode::ClaimConflict,
                ConfigError::Invalid(_)
                | ConfigError::InvalidValue { .. }
                | ConfigError::NotInProject { .. }
                | ConfigError::NotACompany { .. }
                | ConfigError::NotAMapping { .. }
                | ConfigError::PatchNotAMapping
                | ConfigError::PatchParse(_)
                | ConfigError::Slug { .. } => OutcomeCode::InvalidInput,
                _ => continue,
            };
            return (ActionOutcome::Failed, code);
        }
        if let Some(docs) = cause.downcast_ref::<DocsError>() {
            let code = match docs {
                DocsError::NoSuchPath { .. } | DocsError::DomainUnpublished { .. } => {
                    OutcomeCode::NotFound
                }
                DocsError::OutsideRepository { .. }
                | DocsError::OutsidePositions { .. }
                | DocsError::NotATaxonomyFolder { .. } => OutcomeCode::InvalidInput,
                _ => continue,
            };
            return (ActionOutcome::Failed, code);
        }
    }
    (ActionOutcome::Failed, OutcomeCode::Unknown)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::{Command, CommandFactory as _};
    use instrukt_core::capabilities::Action;
    use instrukt_core::state_db::{StateDbError, StoreError};

    use super::*;
    use crate::authorization::{Activity, action, base_descriptor, describe};
    use crate::output;

    fn collect_leaf_paths(cmd: &Command, prefix: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
        let subs: Vec<&Command> = cmd
            .get_subcommands()
            .filter(|sub| sub.get_name() != "help")
            .collect();
        if subs.is_empty() {
            if !prefix.is_empty() {
                out.push(prefix.clone());
            }
            return;
        }
        for sub in subs {
            prefix.push(sub.get_name().to_owned());
            collect_leaf_paths(sub, prefix, out);
            prefix.pop();
        }
    }

    #[test]
    fn every_cli_leaf_path_has_action_and_explicit_governed_or_excluded_classification() {
        let root = crate::Cli::command();
        let mut leaves = Vec::new();
        collect_leaf_paths(&root, &mut Vec::new(), &mut leaves);
        assert!(!leaves.is_empty());

        for leaf in leaves {
            let path: Vec<&str> = leaf.iter().map(String::as_str).collect();
            let spec = base_descriptor(&path).unwrap_or_else(|| {
                panic!(
                    "CLI leaf `{}` is missing from authorization::base_descriptor",
                    path.join(" ")
                )
            });
            assert!(
                matches!(spec.activity, Activity::Governed(_) | Activity::Excluded),
                "CLI leaf `{}` must declare governed or excluded activity",
                path.join(" ")
            );
        }
        // `install --check` is explicitly excluded while `install` is governed.
        let install_check = describe(
            &crate::Cli::command()
                .try_get_matches_from(["instrukt", "install", "--check"])
                .unwrap(),
        )
        .unwrap();
        assert_eq!(install_check.activity, Activity::Excluded);
        assert_eq!(
            base_descriptor(&["install"]).unwrap().governed_action(),
            Some(GovernedAction::Install)
        );
    }

    #[test]
    fn version_refusal_detected_directly_and_through_transparent_and_context_wrappers() {
        let path = PathBuf::from("/tmp/example");
        let direct_errors: Vec<anyhow::Error> = vec![
            ConfigError::NewerSchema {
                path: path.clone(),
                found: 99,
                current: 14,
            }
            .into(),
            ConfigError::OlderSchema {
                path: path.clone(),
                found: 9,
                current: 14,
                door: "instrukt install".into(),
            }
            .into(),
            ConfigError::UnsupportedSchema {
                path: path.clone(),
                found: 1,
                baseline: 9,
            }
            .into(),
            StoreError::Newer {
                store: "the activity store",
                path: path.clone(),
                found: 9,
                known: 1,
            }
            .into(),
            StoreError::Older {
                store: "the activity store",
                path: path.clone(),
                found: 1,
                baseline: 2,
            }
            .into(),
            StoreError::Behind {
                store: "the activity store",
                path: path.clone(),
                found: 1,
                known: 2,
            }
            .into(),
            StateDbError::Newer {
                path: path.clone(),
                found: 99,
                known: 53,
            }
            .into(),
            StateDbError::Older {
                path: path.clone(),
                found: 1,
                baseline: 45,
            }
            .into(),
            StateDbError::Behind {
                path: path.clone(),
                found: 45,
                known: 53,
            }
            .into(),
        ];

        for err in &direct_errors {
            assert!(is_version_refusal(err), "direct error not detected: {err}");
            // Display line must remain clean with no trailing colon or empty marker segment.
            let line = output::error_line(err);
            assert_eq!(line, err.to_string(), "error_line altered stderr: {line}");
        }

        // Wrapped inside WorkError::StateDb, DocsError::Config, and anyhow::Context.
        let wrapped_work: anyhow::Error =
            anyhow::Error::from(WorkError::StateDb(StateDbError::Behind {
                path: path.clone(),
                found: 45,
                known: 53,
            }))
            .context("loading todos");
        assert!(is_version_refusal(&wrapped_work));

        let wrapped_docs_cfg: anyhow::Error =
            anyhow::Error::from(DocsError::Config(ConfigError::OlderSchema {
                path: path.clone(),
                found: 9,
                current: 14,
                door: "instrukt install".into(),
            }))
            .context("reading config");
        assert!(is_version_refusal(&wrapped_docs_cfg));

        // Non-version errors must NOT be classified as version refusals.
        let non_version: anyhow::Error = ConfigError::NotAMapping { path }.into();
        assert!(!is_version_refusal(&non_version));
    }

    #[test]
    fn eval_query_action_and_opening_rules() {
        assert_eq!(action(&["eval", "query"]), Some(Action::EvalRead));
        assert_eq!(action(&["eval", "report"]), Some(Action::EvalRead));

        // Verify synthetic clap command matching `eval query` / `eval report` flags.
        let eval_cmd = Command::new("instrukt").subcommand(
            Command::new("eval")
                .subcommand(
                    Command::new("query")
                        .arg(clap::Arg::new("lens"))
                        .arg(clap::Arg::new("project").long("project"))
                        .arg(clap::Arg::new("company").long("company"))
                        .arg(
                            clap::Arg::new("computers")
                                .long("computer")
                                .action(clap::ArgAction::Append),
                        ),
                )
                .subcommand(
                    Command::new("report").arg(
                        clap::Arg::new("computers")
                            .long("computer")
                            .action(clap::ArgAction::Append),
                    ),
                ),
        );

        let query_own = eval_cmd
            .try_get_matches_from(["instrukt", "eval", "query", "activity", "--company", "acme"])
            .unwrap();
        let spec = describe(&query_own).unwrap();
        assert!(spec.read_only);
        assert_eq!(spec.opening, instrukt_core::home::Opening::Read);
    }
}
