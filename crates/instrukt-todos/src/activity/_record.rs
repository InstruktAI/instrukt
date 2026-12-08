//! Closed types and fail-open recorder for governed actions
//! (`project/instrukt/spec/feature/work/governed-activity`).

use std::fmt;
use std::str::FromStr;

use instrukt_core::home::Home;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::{ActivityStore, EntryScope, GovernedActionRow};

/// Closed set of governed CLI command actions recorded in `governed_actions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum GovernedAction {
    BugsList,
    BugsSuppressions,
    BugsReport,
    BugsSuppress,
    BugsUnsuppress,
    DocsIndex,
    DocsGet,
    DocsFold,
    DocsRender,
    DocsSkills,
    WorkspaceList,
    WorkspaceShow,
    WorkspaceInit,
    WorkspaceUpdate,
    WorkspaceRm,
    WorkspaceRestore,
    TodoList,
    TodoShow,
    TodoCreate,
    TodoUpdate,
    TodoFreeze,
    TodoUnfreeze,
    TodoRemove,
    TodoReactivate,
    TodoStamp,
    TodoWork,
    TodoReply,
    TodoAttempt,
    TodoBind,
    TodoDeliver,
    TodoArtifactsList,
    TodoArtifactsRead,
    TodoArtifactsDiff,
    TodoArtifactsWrite,
    CompanyReply,
    CompanyStatus,
    CompanyMessage,
    CompanyTargets,
    SessionsList,
    HistoryExtract,
    EventsBind,
    EventsRaise,
    EventsList,
    EventsSchema,
    AgentsList,
    AgentsAvailability,
    AgentsStatus,
    ConfigGet,
    ConfigShow,
    ConfigSchema,
    ConfigInit,
    ConfigPatch,
    SecretsSet,
    SecretsGenerate,
    HooksStatus,
    HooksInstall,
    HooksRemove,
    HooksRun,
    Init,
    RepoCommit,
    RepoReclaim,
    RepoSubmit,
    Sync,
    SpecsCoverage,
    SpecsReserve,
    SpecsTrace,
    BlueprintAffected,
    BlueprintPath,
    BlueprintQuery,
    BlueprintExplain,
    BlueprintStatus,
    EvalReport,
    EvalQuery,
    ReviewRecord,
    ReviewExempt,
    ReviewReply,
    ReviewOwnerApprove,
    ReviewShow,
    ReviewRead,
    ReviewExport,
    ReviewImport,
    McpList,
    McpListTools,
    McpCall,
    McpClients,
    McpDiscover,
    McpCheckIngress,
    McpSignOut,
    IsSafe,
    BackupList,
    BackupRun,
    BackupRestore,
    Install,
}

impl GovernedAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BugsList => "bugs.list",
            Self::BugsSuppressions => "bugs.suppressions",
            Self::BugsReport => "bugs.report",
            Self::BugsSuppress => "bugs.suppress",
            Self::BugsUnsuppress => "bugs.unsuppress",
            Self::DocsIndex => "docs.index",
            Self::DocsGet => "docs.get",
            Self::DocsFold => "docs.fold",
            Self::DocsRender => "docs.render",
            Self::DocsSkills => "docs.skills",
            Self::WorkspaceList => "workspace.list",
            Self::WorkspaceShow => "workspace.show",
            Self::WorkspaceInit => "workspace.init",
            Self::WorkspaceUpdate => "workspace.update",
            Self::WorkspaceRm => "workspace.rm",
            Self::WorkspaceRestore => "workspace.restore",
            Self::TodoList => "todo.list",
            Self::TodoShow => "todo.show",
            Self::TodoCreate => "todo.create",
            Self::TodoUpdate => "todo.update",
            Self::TodoFreeze => "todo.freeze",
            Self::TodoUnfreeze => "todo.unfreeze",
            Self::TodoRemove => "todo.remove",
            Self::TodoReactivate => "todo.reactivate",
            Self::TodoStamp => "todo.stamp",
            Self::TodoWork => "todo.work",
            Self::TodoReply => "todo.reply",
            Self::TodoAttempt => "todo.attempt",
            Self::TodoBind => "todo.bind",
            Self::TodoDeliver => "todo.deliver",
            Self::TodoArtifactsList => "todo.artifacts.list",
            Self::TodoArtifactsRead => "todo.artifacts.read",
            Self::TodoArtifactsDiff => "todo.artifacts.diff",
            Self::TodoArtifactsWrite => "todo.artifacts.write",
            Self::CompanyReply => "company.reply",
            Self::CompanyStatus => "company.status",
            Self::CompanyMessage => "company.message",
            Self::CompanyTargets => "company.targets",
            Self::SessionsList => "sessions.list",
            Self::HistoryExtract => "history.extract",
            Self::EventsBind => "events.bind",
            Self::EventsRaise => "events.raise",
            Self::EventsList => "events.list",
            Self::EventsSchema => "events.schema",
            Self::AgentsList => "agents.list",
            Self::AgentsAvailability => "agents.availability",
            Self::AgentsStatus => "agents.status",
            Self::ConfigGet => "config.get",
            Self::ConfigShow => "config.show",
            Self::ConfigSchema => "config.schema",
            Self::ConfigInit => "config.init",
            Self::ConfigPatch => "config.patch",
            Self::SecretsSet => "secrets.set",
            Self::SecretsGenerate => "secrets.generate",
            Self::HooksStatus => "hooks.status",
            Self::HooksInstall => "hooks.install",
            Self::HooksRemove => "hooks.remove",
            Self::HooksRun => "hooks.run",
            Self::Init => "init",
            Self::RepoCommit => "repo.commit",
            Self::RepoReclaim => "repo.reclaim",
            Self::RepoSubmit => "repo.submit",
            Self::Sync => "sync",
            Self::SpecsCoverage => "specs.coverage",
            Self::SpecsReserve => "specs.reserve",
            Self::SpecsTrace => "specs.trace",
            Self::BlueprintAffected => "blueprint.affected",
            Self::BlueprintPath => "blueprint.path",
            Self::BlueprintQuery => "blueprint.query",
            Self::BlueprintExplain => "blueprint.explain",
            Self::BlueprintStatus => "blueprint.status",
            Self::EvalReport => "eval.report",
            Self::EvalQuery => "eval.query",
            Self::ReviewRecord => "review.record",
            Self::ReviewExempt => "review.exempt",
            Self::ReviewReply => "review.reply",
            Self::ReviewOwnerApprove => "review.owner-approve",
            Self::ReviewShow => "review.show",
            Self::ReviewRead => "review.read",
            Self::ReviewExport => "review.export",
            Self::ReviewImport => "review.import",
            Self::McpList => "mcp.list",
            Self::McpListTools => "mcp.list-tools",
            Self::McpCall => "mcp.call",
            Self::McpClients => "mcp.clients",
            Self::McpDiscover => "mcp.discover",
            Self::McpCheckIngress => "mcp.check-ingress",
            Self::McpSignOut => "mcp.sign-out",
            Self::IsSafe => "is-safe",
            Self::BackupList => "backup.list",
            Self::BackupRun => "backup.run",
            Self::BackupRestore => "backup.restore",
            Self::Install => "install",
        }
    }
}

impl fmt::Display for GovernedAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a governed action ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionOutcome {
    Completed,
    Refused,
    Failed,
}

impl ActionOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Refused => "refused",
            Self::Failed => "failed",
        }
    }
}

impl fmt::Display for ActionOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ActionOutcome {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "completed" => Ok(Self::Completed),
            "refused" => Ok(Self::Refused),
            "failed" => Ok(Self::Failed),
            _ => Err(()),
        }
    }
}

/// Closed refusal or failure reason code derived strictly from typed errors
/// (never from parsing error message text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeCode {
    RoleScopeRefused,
    CompanyBoundaryRefused,
    ObjectClaimRefused,
    CatalogDefect,
    PhaseConflict,
    ClaimConflict,
    NotFound,
    InvalidInput,
    Unknown,
}

impl OutcomeCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RoleScopeRefused => "role_scope_refused",
            Self::CompanyBoundaryRefused => "company_boundary_refused",
            Self::ObjectClaimRefused => "object_claim_refused",
            Self::CatalogDefect => "catalog_defect",
            Self::PhaseConflict => "phase_conflict",
            Self::ClaimConflict => "claim_conflict",
            Self::NotFound => "not_found",
            Self::InvalidInput => "invalid_input",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for OutcomeCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Pointer-only governed-action entry submitted by the CLI boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GovernedEntry {
    pub occurred_at: Timestamp,
    pub machine_id: String,
    pub session_id: Option<String>,
    pub role: Option<String>,
    pub human_involved: Option<bool>,
    pub scope: EntryScope,
    pub eval_fingerprint: Option<String>,
    pub action: GovernedAction,
    pub subject: Option<String>,
    pub outcome: ActionOutcome,
    pub code: Option<OutcomeCode>,
    pub result_ref: Option<String>,
}

/// Appends `entry` to `state/activity.db` on the hot write path (`SyncMode::Normal`,
/// 250 ms lock and busy wait). Any lock timeout, version mismatch, or SQLite
/// error is logged via `tracing::warn!` and never fails or alters the command.
pub fn record_best_effort(home: &Home, entry: GovernedEntry) {
    let action_name = entry.action.as_str();
    let row = GovernedActionRow {
        occurred_at: entry.occurred_at,
        machine_id: entry.machine_id,
        session_id: entry.session_id,
        role: entry.role,
        human_involved: entry.human_involved,
        scope: entry.scope,
        eval_fingerprint: entry.eval_fingerprint,
        action: action_name.to_owned(),
        subject: entry.subject,
        outcome: entry.outcome.as_str().to_owned(),
        code: entry.code.map(|c| c.as_str().to_owned()),
        result_ref: entry.result_ref,
    };
    if let Err(error) = ActivityStore::append_governed(home, &row) {
        tracing::warn!(
            event = "governed_activity_record_dropped",
            action = action_name,
            error = %error,
            "could not record governed action; command outcome unchanged"
        );
    }
}
