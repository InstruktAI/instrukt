//! Closed types and fail-open recorder for governed actions
//! (`project/instrukt/spec/feature/work/governed-activity`).

use std::fmt;
use std::str::FromStr;

use instrukt_core::home::Home;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::{ActivityStore, EntryScope, GovernedActionRow};

/// Closed set of governed CLI command actions recorded in `governed_actions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GovernedAction {
    BugsList,
    BugsSuppressions,
    BugsReport,
    BugsSuppress,
    BugsUnsuppress,
    DocsIndex,
    DocsGet,
    DocsFold,
    DocsSkills,
    WorkspaceList,
    WorkspaceShow,
    WorkspaceInit,
    WorkspaceUpdate,
    WorkspaceRecord,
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
    CompanyAdminister,
    CompanyMessage,
    CompanyReact,
    CompanyScheduledList,
    CompanyScheduledCancel,
    CompanyMembers,
    CompanyChannels,
    CompanyRead,
    CompanyCustomerChannelShow,
    CompanyCustomerChannelEnsure,
    CompanyCustomerChannelInvite,
    CompanyCustomerChannelForget,
    /// Retired from CLI emission; kept strictly to deserialize immutable
    /// historical `state/activity.db` rows.
    CompanyTargets,
    SessionsList,
    HistoryExtract,
    EventsBind,
    EventsRaise,
    EventsAlert,
    EventsList,
    EventsSchema,
    AgentsList,
    AgentsAvailability,
    AgentsSelect,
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
    McpSignIn,
    McpSignOut,
    BackupList,
    BackupRun,
    BackupRestore,
    IngressProvision,
    IngressRevoke,
    Install,
    Feedback,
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
            Self::DocsSkills => "docs.skills",
            Self::WorkspaceList => "workspace.list",
            Self::WorkspaceShow => "workspace.show",
            Self::WorkspaceInit => "workspace.init",
            Self::WorkspaceUpdate => "workspace.update",
            Self::WorkspaceRecord => "workspace.record",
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
            Self::CompanyAdminister => "company.administer",
            Self::CompanyMessage => "company.message",
            Self::CompanyReact => "company.react",
            Self::CompanyScheduledList => "company.scheduled.list",
            Self::CompanyScheduledCancel => "company.scheduled.cancel",
            Self::CompanyMembers => "company.members",
            Self::CompanyChannels => "company.channels",
            Self::CompanyRead => "company.read",
            Self::CompanyCustomerChannelShow => "company.customer-channel.show",
            Self::CompanyCustomerChannelEnsure => "company.customer-channel.ensure",
            Self::CompanyCustomerChannelInvite => "company.customer-channel.invite",
            Self::CompanyCustomerChannelForget => "company.customer-channel.forget",
            Self::CompanyTargets => "company.targets",
            Self::SessionsList => "sessions.list",
            Self::HistoryExtract => "history.extract",
            Self::EventsBind => "events.bind",
            Self::EventsRaise => "events.raise",
            Self::EventsAlert => "events.alert",
            Self::EventsList => "events.list",
            Self::EventsSchema => "events.schema",
            Self::AgentsList => "agents.list",
            Self::AgentsAvailability => "agents.availability",
            Self::AgentsSelect => "agents.select",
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
            Self::McpSignIn => "mcp.sign-in",
            Self::McpSignOut => "mcp.sign-out",
            Self::BackupList => "backup.list",
            Self::BackupRun => "backup.run",
            Self::BackupRestore => "backup.restore",
            Self::IngressProvision => "ingress.provision",
            Self::IngressRevoke => "ingress.revoke",
            Self::Install => "install",
            Self::Feedback => "feedback",
        }
    }
}

impl fmt::Display for GovernedAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for GovernedAction {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "bugs.list" => Self::BugsList,
            "bugs.suppressions" => Self::BugsSuppressions,
            "bugs.report" => Self::BugsReport,
            "bugs.suppress" => Self::BugsSuppress,
            "bugs.unsuppress" => Self::BugsUnsuppress,
            "docs.index" => Self::DocsIndex,
            "docs.get" => Self::DocsGet,
            "docs.fold" => Self::DocsFold,
            "docs.skills" => Self::DocsSkills,
            "workspace.list" => Self::WorkspaceList,
            "workspace.show" => Self::WorkspaceShow,
            "workspace.init" => Self::WorkspaceInit,
            "workspace.update" => Self::WorkspaceUpdate,
            "workspace.record" => Self::WorkspaceRecord,
            "workspace.rm" => Self::WorkspaceRm,
            "workspace.restore" => Self::WorkspaceRestore,
            "todo.list" => Self::TodoList,
            "todo.show" => Self::TodoShow,
            "todo.create" => Self::TodoCreate,
            "todo.update" => Self::TodoUpdate,
            "todo.freeze" => Self::TodoFreeze,
            "todo.unfreeze" => Self::TodoUnfreeze,
            "todo.remove" => Self::TodoRemove,
            "todo.reactivate" => Self::TodoReactivate,
            "todo.stamp" => Self::TodoStamp,
            "todo.work" => Self::TodoWork,
            "todo.reply" => Self::TodoReply,
            "todo.attempt" => Self::TodoAttempt,
            "todo.bind" => Self::TodoBind,
            "todo.deliver" => Self::TodoDeliver,
            "todo.artifacts.list" => Self::TodoArtifactsList,
            "todo.artifacts.read" => Self::TodoArtifactsRead,
            "todo.artifacts.diff" => Self::TodoArtifactsDiff,
            "todo.artifacts.write" => Self::TodoArtifactsWrite,
            "company.reply" => Self::CompanyReply,
            "company.status" => Self::CompanyStatus,
            "company.administer" => Self::CompanyAdminister,
            "company.message" => Self::CompanyMessage,
            "company.react" => Self::CompanyReact,
            "company.scheduled.list" => Self::CompanyScheduledList,
            "company.scheduled.cancel" => Self::CompanyScheduledCancel,
            "company.members" => Self::CompanyMembers,
            "company.channels" => Self::CompanyChannels,
            "company.read" => Self::CompanyRead,
            "company.customer-channel.show" => Self::CompanyCustomerChannelShow,
            "company.customer-channel.ensure" => Self::CompanyCustomerChannelEnsure,
            "company.customer-channel.invite" => Self::CompanyCustomerChannelInvite,
            "company.customer-channel.forget" => Self::CompanyCustomerChannelForget,
            "company.targets" => Self::CompanyTargets,
            "sessions.list" => Self::SessionsList,
            "history.extract" => Self::HistoryExtract,
            "events.bind" => Self::EventsBind,
            "events.raise" => Self::EventsRaise,
            "events.alert" => Self::EventsAlert,
            "events.list" => Self::EventsList,
            "events.schema" => Self::EventsSchema,
            "agents.list" => Self::AgentsList,
            "agents.availability" => Self::AgentsAvailability,
            "agents.select" => Self::AgentsSelect,
            "agents.status" => Self::AgentsStatus,
            "config.get" => Self::ConfigGet,
            "config.show" => Self::ConfigShow,
            "config.schema" => Self::ConfigSchema,
            "config.init" => Self::ConfigInit,
            "config.patch" => Self::ConfigPatch,
            "secrets.set" => Self::SecretsSet,
            "secrets.generate" => Self::SecretsGenerate,
            "hooks.status" => Self::HooksStatus,
            "hooks.install" => Self::HooksInstall,
            "hooks.remove" => Self::HooksRemove,
            "hooks.run" => Self::HooksRun,
            "init" => Self::Init,
            "repo.commit" => Self::RepoCommit,
            "repo.reclaim" => Self::RepoReclaim,
            "repo.submit" => Self::RepoSubmit,
            "sync" => Self::Sync,
            "specs.coverage" => Self::SpecsCoverage,
            "specs.reserve" => Self::SpecsReserve,
            "specs.trace" => Self::SpecsTrace,
            "blueprint.affected" => Self::BlueprintAffected,
            "blueprint.path" => Self::BlueprintPath,
            "blueprint.query" => Self::BlueprintQuery,
            "blueprint.explain" => Self::BlueprintExplain,
            "blueprint.status" => Self::BlueprintStatus,
            "eval.report" => Self::EvalReport,
            "eval.query" => Self::EvalQuery,
            "review.record" => Self::ReviewRecord,
            "review.exempt" => Self::ReviewExempt,
            "review.reply" => Self::ReviewReply,
            "review.owner-approve" => Self::ReviewOwnerApprove,
            "review.show" => Self::ReviewShow,
            "review.read" => Self::ReviewRead,
            "review.export" => Self::ReviewExport,
            "review.import" => Self::ReviewImport,
            "mcp.list" => Self::McpList,
            "mcp.list-tools" => Self::McpListTools,
            "mcp.call" => Self::McpCall,
            "mcp.clients" => Self::McpClients,
            "mcp.discover" => Self::McpDiscover,
            "mcp.check-ingress" => Self::McpCheckIngress,
            "mcp.sign-in" => Self::McpSignIn,
            "mcp.sign-out" => Self::McpSignOut,
            "backup.list" => Self::BackupList,
            "backup.run" => Self::BackupRun,
            "backup.restore" => Self::BackupRestore,
            "ingress.provision" => Self::IngressProvision,
            "ingress.revoke" => Self::IngressRevoke,
            "install" => Self::Install,
            "feedback" => Self::Feedback,
            _ => return Err(()),
        })
    }
}

impl Serialize for GovernedAction {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for GovernedAction {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        raw.parse::<Self>()
            .map_err(|()| serde::de::Error::custom(format!("unknown governed action {raw:?}")))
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

impl FromStr for OutcomeCode {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "role_scope_refused" => Self::RoleScopeRefused,
            "company_boundary_refused" => Self::CompanyBoundaryRefused,
            "object_claim_refused" => Self::ObjectClaimRefused,
            "catalog_defect" => Self::CatalogDefect,
            "phase_conflict" => Self::PhaseConflict,
            "claim_conflict" => Self::ClaimConflict,
            "not_found" => Self::NotFound,
            "invalid_input" => Self::InvalidInput,
            "unknown" => Self::Unknown,
            _ => return Err(()),
        })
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
        action: entry.action,
        subject: entry.subject,
        outcome: entry.outcome,
        code: entry.code,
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

#[cfg(test)]
mod tests {
    use super::{ActionOutcome, GovernedAction, OutcomeCode};

    #[test]
    fn closed_vocabularies_round_trip_and_reject_unknown_values() {
        let actions = [
            GovernedAction::DocsGet,
            GovernedAction::RepoCommit,
            GovernedAction::TodoArtifactsWrite,
            GovernedAction::EvalQuery,
            GovernedAction::Sync,
        ];
        for action in actions {
            let parsed: GovernedAction = action.as_str().parse().unwrap();
            assert_eq!(parsed, action);
            let wire = serde_json::to_string(&action).unwrap();
            let back: GovernedAction = serde_json::from_str(&wire).unwrap();
            assert_eq!(back, action);
        }
        insta::assert_json_snapshot!(
            "closed-vocabularies-wire",
            serde_json::json!({
                "actions": actions,
                "outcomes": [ActionOutcome::Completed, ActionOutcome::Refused, ActionOutcome::Failed],
                "codes": [
                    OutcomeCode::RoleScopeRefused,
                    OutcomeCode::CompanyBoundaryRefused,
                    OutcomeCode::ObjectClaimRefused,
                    OutcomeCode::CatalogDefect,
                    OutcomeCode::PhaseConflict,
                    OutcomeCode::ClaimConflict,
                    OutcomeCode::NotFound,
                    OutcomeCode::InvalidInput,
                    OutcomeCode::Unknown,
                ],
            })
        );
        for action in [
            GovernedAction::CompanyMembers,
            GovernedAction::CompanyChannels,
            GovernedAction::CompanyScheduledList,
            GovernedAction::CompanyScheduledCancel,
            GovernedAction::CompanyTargets,
            GovernedAction::CompanyReact,
            GovernedAction::CompanyCustomerChannelShow,
            GovernedAction::CompanyCustomerChannelEnsure,
            GovernedAction::CompanyCustomerChannelInvite,
            GovernedAction::CompanyCustomerChannelForget,
        ] {
            let parsed: GovernedAction = action.as_str().parse().unwrap();
            assert_eq!(parsed, action);
            let wire = serde_json::to_string(&action).unwrap();
            let back: GovernedAction = serde_json::from_str(&wire).unwrap();
            assert_eq!(back, action);
        }
        assert_eq!(
            "company.members".parse::<GovernedAction>(),
            Ok(GovernedAction::CompanyMembers)
        );
        assert_eq!(
            "company.channels".parse::<GovernedAction>(),
            Ok(GovernedAction::CompanyChannels)
        );
        assert_eq!(
            "company.scheduled.list".parse::<GovernedAction>(),
            Ok(GovernedAction::CompanyScheduledList)
        );
        assert_eq!(
            "company.scheduled.cancel".parse::<GovernedAction>(),
            Ok(GovernedAction::CompanyScheduledCancel)
        );
        assert_eq!(
            "company.targets".parse::<GovernedAction>(),
            Ok(GovernedAction::CompanyTargets)
        );
        assert!("bogus.action".parse::<GovernedAction>().is_err());
        assert!("permission_denied".parse::<OutcomeCode>().is_err());
        assert!("command_failed".parse::<OutcomeCode>().is_err());
        assert!("bogus".parse::<ActionOutcome>().is_err());
    }
}
