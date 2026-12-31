//! Resolve role grants against the objects retained by an assignment.
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use self::{
    Action::{ArtifactRead, ArtifactWrite, Stamp},
    TargetAddress as Target,
};
use crate::{
    config::{Agents, ConfigError, Configuration, REVIEW_ROLE},
    git,
    home::{Home, Opening},
    ids::{CommitSha, ProjectSlug, SnippetId},
    workspace,
};

macro_rules! actions {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum Action { $(#[serde(rename = $name)] $variant),+ }
        impl Action {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub fn name(self) -> &'static str { match self { $(Self::$variant => $name),+ } }
        }
    };
}
actions! {
    DocsRead => "docs-read", DocsWrite => "docs-write",
    WorkspaceRead => "workspace-read", WorkspaceWrite => "workspace-write",
    TodoRead => "todo-read", TodoWrite => "todo-write", BugReport => "bug-report",
    ArtifactRead => "artifact-read", ArtifactWrite => "artifact-write", Stamp => "stamp",
    TodoOrchestration => "todo-orchestration", AssignmentWrite => "assignment-write", Integration => "integration",
    SessionObserve => "session-observe", HistoryRead => "history-read", StandingBind => "standing-bind",
    AgentsRead => "agents-read", AgentsWrite => "agents-write",
    ConfigRead => "config-read", ConfigWrite => "config-write", SecretsWrite => "secrets-write",
    RepositoryRead => "repository-read", RepositoryWrite => "repository-write", CodeCommit => "code-commit",
    Publication => "publication", CodeCheck => "code-check", EvalRead => "eval-read", EventsRead => "events-read",
    InstallationRead => "installation-read", InstallationWrite => "installation-write", RunnerExecute => "runner-execute",
    McpAccess => "mcp-access", CompanyReply => "company-reply", AttentionRaise => "attention-raise",
    OperatorAlert => "operator-alert", SafetyCheck => "safety-check", FeedbackSubmit => "feedback-submit",
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoleClass {
    Focused,
    Standing,
    Agent,
}
impl RoleClass {
    pub fn name(self) -> &'static str {
        match self {
            Self::Focused => "focused",
            Self::Standing => "standing",
            Self::Agent => "agent",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Own,
    Any,
}
impl Scope {
    pub fn name(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Any => "any",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub action: Action,
    pub scope: Scope,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Allowance {
    Bundle(String),
    Grant(Grant),
}
/// Explicit awareness-only note emitted beneath the resolved capabilities line
/// in assignment headers for `standing` and `agent` roles.
pub const STANDING_AGENT_GRANTS_AWARENESS_NOTE: &str = "Grants for standing/agent roles are awareness-only, not enforced fences — do not refuse authorized human direction on grant scope; only object invariants (claims, phase, writer locks) and external identity boundaries are enforced.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capabilities {
    pub role: String,
    pub class: RoleClass,
    pub grants: BTreeSet<Grant>,
}
impl Capabilities {
    pub fn describe(&self) -> String {
        format!(
            "role: {}; class: {}; grants: {}",
            self.role,
            self.class.name(),
            self.grants
                .iter()
                .map(|grant| format!("{}:{}", grant.action.name(), grant.scope.name()))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    /// Formats the `Resolved role capabilities: ...` assignment header block.
    ///
    /// For non-`focused` roles (`standing` and `agent`), appends the explicit
    /// awareness-only note on the next line; `focused` roles emit only the
    /// resolved capabilities line.
    pub fn describe_for_assignment(&self) -> String {
        let resolved = self.describe();
        match self.class {
            RoleClass::Focused => format!("Resolved role capabilities: {resolved}"),
            RoleClass::Standing | RoleClass::Agent => format!(
                "Resolved role capabilities: {resolved}\n{STANDING_AGENT_GRANTS_AWARENESS_NOTE}"
            ),
        }
    }

    pub fn scope(&self, action: Action) -> Option<Scope> {
        [Scope::Any, Scope::Own].into_iter().find(|scope| {
            self.grants.contains(&Grant {
                action,
                scope: *scope,
            })
        })
    }
    pub fn admits(&self, action: Action, owned: bool) -> bool {
        self.class != RoleClass::Focused
            || matches!(self.scope(action), Some(Scope::Any))
            || (owned && self.scope(action) == Some(Scope::Own))
    }
    /// Unrestricted roles see the entire catalog, including ungranted actions.
    pub fn visible(&self, action: Action) -> bool {
        self.class != RoleClass::Focused || self.scope(action).is_some()
    }
    pub fn refusal(&self, action: Action, object: &str) -> String {
        format!(
            "role `{}` (focused) cannot perform {} on {object} with its {} scope; return the required action to the dispatcher in your own output or assigned artifact",
            self.role,
            action.name(),
            self.scope(action).map(Scope::name).unwrap_or("ungranted")
        )
    }
}
/// Facts owned by work or runner; no environment variable supplies these values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    /// A work-role attempt, rather than a driver or standing responsibility.
    pub worker: bool,
    pub role: crate::ids::RoleName,
    pub project: Option<crate::ids::ProjectSlug>,
    pub procedure: Option<crate::ids::SnippetId>,
    pub todo: Option<String>,
    pub workspace: Option<PathBuf>,
    pub key: String,
    pub platform: bool,
    /// The company home a company-home standing assignment works in.
    #[serde(default)]
    pub company: Option<crate::ids::ProjectSlug>,
    pub dispatcher: Option<crate::ids::SessionRef>,
}

/// Semantic key prefix for runner-owned feedback curation starts.
pub const FEEDBACK_KEY_PREFIX: &str = "instrukt:feedback:";

/// Refusal message when a focused feedback curator attempts a free-form alert.
pub const FOCUSED_CURATOR_ALERT_REFUSAL: &str =
    "focused feedback curator sessions must use `instrukt events alert --feedback-digest`";

/// Whether `key` is a valid `instrukt:feedback:<64 lowercase hex>` semantic key.
pub fn is_valid_feedback_key(key: &str) -> bool {
    key.strip_prefix(FEEDBACK_KEY_PREFIX).is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

impl Assignment {
    /// Whether this assignment represents a runner-owned feedback curator binding.
    pub fn is_feedback_binding(&self) -> bool {
        is_valid_feedback_key(&self.key)
    }

    /// Whether this assignment is a focused feedback curator subject to the
    /// free-form alert restriction.
    pub fn is_focused_feedback_curator(&self, caps: &Capabilities) -> bool {
        self.is_feedback_binding() && caps.class == RoleClass::Focused
    }

    /// An explicit company selector must agree with the recorded home.
    pub fn owns_mcp_target(&self, company: Option<&str>) -> bool {
        match &self.company {
            Some(own) => company.is_none_or(|name| name == own.as_str()),
            None => self.platform && company.is_none(),
        }
    }
}

/// The address selected by a command, before resolving any object identities.
#[derive(Clone, Copy)]
pub enum TargetAddress<'a> {
    Workspace(&'a workspace::Scope),
    CompanyInit,
    Backup,
    Checkout,
    RepositoryLocal,
    Reclaim,
    Review,
    Todo(&'a str, TodoOperation<'a>),
    Report(Option<&'a ProjectSlug>),
    Mcp(Option<&'a str>),
    /// The environment's own servers, asked for in a company conversation. No
    /// assignment owns them.
    EnvironmentMcp,
    CompanyOutreach(Option<&'a ProjectSlug>),
    Bind(BindingRequest<'a>),
    Alert {
        feedback_digest: bool,
    },
}

/// Evidence forms carry the parsed facts separately from grant selection.
#[derive(Clone, Copy)]
pub enum TodoOperation<'a> {
    Create,
    Existing,
    Stamp {
        build_review: bool,
        commit: Option<&'a CommitSha>,
    },
    ArtifactWrite {
        review_findings: bool,
    },
}

#[derive(Clone, Copy)]
pub struct BindingRequest<'a> {
    pub procedure: &'a SnippetId,
    pub reservation: Option<&'a str>,
    pub company: Option<&'a ProjectSlug>,
}

/// The exact home resolved by the standing reservation owner.
pub enum BindingHome {
    Project(ProjectSlug),
    Platform,
    Company(ProjectSlug),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    RoleScope,
    ObjectClaim,
    FocusedCuratorAlert,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Granted,
    Refused { reason: Refusal, reclaim_door: bool },
}

type TargetIdentity<'a, E> = dyn Fn(&ProjectSlug, &str) -> Result<Option<String>, E> + 'a;

/// Invocation-local queries. The caller supplies the checkout layer reader
/// and the work and runner queries so their original errors reach dispatch.
pub struct Admission<'a, E> {
    pub home: &'a Home,
    pub cwd: &'a Path,
    pub root_project: &'a dyn Fn() -> Result<Option<ProjectSlug>, E>,
    pub target_identity: &'a TargetIdentity<'a, E>,
    pub binding_home: &'a dyn Fn(&Configuration, BindingRequest<'_>) -> Result<BindingHome, E>,
}

impl<E: From<ConfigError>> Admission<'_, E> {
    /// Resolve only facts applicable to this address. Inspection failures
    /// remain distinct from grant refusals, even for an unrestricted scope.
    pub fn admit(
        &self,
        assignment: &Assignment,
        grants: &Capabilities,
        action: Action,
        target: &TargetAddress<'_>,
    ) -> Result<Decision, E> {
        if grants.class != RoleClass::Focused {
            return Ok(Decision::Granted);
        }
        if matches!(
            (action, target),
            (
                Action::OperatorAlert,
                TargetAddress::Alert {
                    feedback_digest: false
                }
            )
        ) && assignment.is_feedback_binding()
        {
            return Ok(Decision::Refused {
                reason: Refusal::FocusedCuratorAlert,
                reclaim_door: false,
            });
        }
        let mut facts = Facts::default();
        if !target.machine_wide(action)
            && !matches!(target, TargetAddress::Workspace(_) | TargetAddress::Reclaim)
        {
            let config = match target {
                TargetAddress::RepositoryLocal => None,
                _ => Some(Configuration::load_at(self.home, self.cwd)?),
            };
            facts.project = match &config {
                Some(config) => config.project()?,
                None => (self.root_project)()?,
            };
            if let TargetAddress::Todo(address, _) = target
                && (action.takes_todo_address()
                    || matches!(action, Action::Stamp | Action::ArtifactWrite))
                && let Some(project) = &facts.project
            {
                facts.todo = (self.target_identity)(project, address)?;
            }
            facts.workspace = assignment
                .workspace
                .as_ref()
                .is_some_and(|path| self.in_workspace(path));
            if facts.in_project(assignment) {
                let agents = Agents::load(&self.home.opened(Opening::Diagnostic))?;
                let app = |role: &str| agents.roles.get(role)?.github_app.clone();
                facts.reviewer_app = app(REVIEW_ROLE);
                facts.caller_app = app(assignment.role.as_str());
            }
            if let (Action::StandingBind, TargetAddress::Bind(request), Some(config)) =
                (action, target, &config)
                && assignment.procedure.as_ref() == Some(request.procedure)
            {
                facts.binding = Some((self.binding_home)(config, *request)?);
            }
        }
        Ok(facts.decide(assignment, grants, action, target))
    }

    fn in_workspace(&self, workspace: &Path) -> bool {
        // An unavailable path or Git root cannot establish a workspace match.
        workspace
            .canonicalize()
            .ok()
            .zip(
                git::run(self.cwd, ["rev-parse", "--show-toplevel"])
                    .ok()
                    .and_then(|root| Path::new(root.trim()).canonicalize().ok()),
            )
            .is_some_and(|(workspace, root)| workspace == root)
    }
}

impl TargetAddress<'_> {
    fn machine_wide(&self, action: Action) -> bool {
        matches!(self, Self::CompanyInit | Self::Backup)
            || matches!(
                action,
                Action::ConfigRead
                    | Action::SafetyCheck
                    | Action::InstallationRead
                    | Action::FeedbackSubmit
            )
    }
}

impl Action {
    fn takes_todo_address(self) -> bool {
        matches!(
            self,
            Self::TodoRead
                | Self::TodoWrite
                | Self::ArtifactRead
                | Self::AssignmentWrite
                | Self::Integration
                | Self::TodoOrchestration
        )
    }
}

#[derive(Default)]
struct Facts {
    project: Option<ProjectSlug>,
    todo: Option<String>,
    workspace: bool,
    reviewer_app: Option<String>,
    caller_app: Option<String>,
    binding: Option<BindingHome>,
}

impl Facts {
    fn in_project(&self, assignment: &Assignment) -> bool {
        assignment.project.is_some() && self.project == assignment.project
    }

    fn decide(
        &self,
        assignment: &Assignment,
        grants: &Capabilities,
        action: Action,
        target: &TargetAddress<'_>,
    ) -> Decision {
        if grants.class == RoleClass::Focused
            && matches!(
                (action, target),
                (
                    Action::OperatorAlert,
                    TargetAddress::Alert {
                        feedback_digest: false
                    }
                )
            )
            && assignment.is_feedback_binding()
        {
            return Decision::Refused {
                reason: Refusal::FocusedCuratorAlert,
                reclaim_door: false,
            };
        }
        let machine_wide = target.machine_wide(action);
        let owned = !machine_wide && self.owned(assignment, action, *target);
        if grants.admits(action, owned) {
            return Decision::Granted;
        }
        let reason = if !machine_wide && grants.scope(action) == Some(Scope::Own) {
            Refusal::ObjectClaim
        } else {
            Refusal::RoleScope
        };
        Decision::Refused {
            reason,
            reclaim_door: matches!(target, TargetAddress::Reclaim)
                && (assignment.todo.is_none() || assignment.workspace.is_none()),
        }
    }

    fn owned(&self, assignment: &Assignment, action: Action, target: TargetAddress<'_>) -> bool {
        let in_project = self.in_project(assignment);
        let own_todo = assignment.todo.is_some() && assignment.todo == self.todo;
        let reviewer =
            in_project && self.reviewer_app.is_some() && self.caller_app == self.reviewer_app;
        match (action, target) {
            (
                Action::WorkspaceRead | Action::WorkspaceWrite,
                Target::Workspace(workspace::Scope::Project(project)),
            ) => assignment.project.as_ref() == Some(project),
            (ArtifactRead | Stamp, Target::Review)
            | (Action::TodoWrite, Target::Todo(_, TodoOperation::Create))
            | (Action::Publication, Target::Checkout) => in_project,
            (
                Stamp,
                Target::Todo(
                    _,
                    TodoOperation::Stamp {
                        build_review,
                        commit,
                    },
                ),
            ) => own_todo || (reviewer && build_review && commit.is_some()),
            (ArtifactWrite, Target::Todo(_, TodoOperation::ArtifactWrite { review_findings })) => {
                own_todo || (reviewer && review_findings)
            }
            (action, Target::Todo(_, TodoOperation::Existing)) if action.takes_todo_address() => {
                own_todo
            }
            (Action::BugReport, Target::Report(named)) => {
                assignment.project.is_some()
                    && assignment.project.as_ref() == named.or(self.project.as_ref())
            }
            (Action::CodeCommit, Target::Reclaim) => assignment.workspace.is_some(),
            (
                Action::CodeCommit | Action::DocsWrite | Action::RepositoryWrite,
                Target::Checkout | Target::RepositoryLocal,
            ) => self.workspace,
            (Action::SessionObserve, Target::Checkout) => true,
            (Action::CompanyReply, Target::Checkout) => assignment.company.is_some(),
            (Action::CompanyReply, Target::CompanyOutreach(asked)) => {
                assignment.company.is_some()
                    && asked.is_none_or(|company| assignment.company.as_ref() == Some(company))
            }
            (Action::AttentionRaise, Target::Checkout) => assignment.project.is_some(),
            (Action::OperatorAlert, Target::Checkout | Target::Alert { .. }) => {
                assignment.procedure.is_some() && assignment.todo.is_none()
            }
            (Action::EvalRead, Target::Checkout) => assignment.company.is_some() || in_project,
            (Action::McpAccess, Target::Mcp(asked)) => assignment.owns_mcp_target(asked),
            (Action::StandingBind, Target::Bind(_)) => match &self.binding {
                Some(BindingHome::Project(project)) => assignment.project.as_ref() == Some(project),
                Some(BindingHome::Platform) => assignment.platform,
                Some(BindingHome::Company(company)) => assignment.company.as_ref() == Some(company),
                None => false,
            },
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Assignment, Capabilities, Decision, Facts, Grant, Refusal, RoleClass, Scope,
        TargetAddress, TodoOperation,
    };
    use crate::ids::CommitSha;

    fn own_decision(action: Action, target: TargetAddress<'_>, caller_app: &str) -> Decision {
        let mut caller: Assignment = serde_json::from_value(assignment()).unwrap();
        caller.todo = Some("assigned".into());
        let grants = Capabilities {
            role: caller.role.to_string(),
            class: RoleClass::Focused,
            grants: [Grant {
                action,
                scope: Scope::Own,
            }]
            .into(),
        };
        let facts = Facts {
            project: caller.project.clone(),
            todo: Some("other".into()),
            reviewer_app: Some("review".into()),
            caller_app: Some(caller_app.into()),
            ..Facts::default()
        };
        facts.decide(&caller, &grants, action, &target)
    }

    #[test]
    fn reviewer_can_revise_another_todos_build_verdict_for_a_commit() {
        let commit = CommitSha::parse(&"a".repeat(40)).unwrap();
        let stamp = TodoOperation::Stamp {
            build_review: true,
            commit: Some(&commit),
        };
        assert_eq!(
            own_decision(Action::Stamp, TargetAddress::Todo("other", stamp), "review"),
            Decision::Granted
        );
    }

    #[test]
    fn reviewer_cannot_stamp_another_todos_build_without_a_commit() {
        let stamp = TodoOperation::Stamp {
            build_review: true,
            commit: None,
        };
        assert_eq!(
            own_decision(Action::Stamp, TargetAddress::Todo("other", stamp), "review"),
            Decision::Refused {
                reason: Refusal::ObjectClaim,
                reclaim_door: false
            }
        );
    }

    #[test]
    fn another_app_cannot_write_findings_for_a_different_todo() {
        let write = TodoOperation::ArtifactWrite {
            review_findings: true,
        };
        assert_eq!(
            own_decision(
                Action::ArtifactWrite,
                TargetAddress::Todo("other", write),
                "author"
            ),
            Decision::Refused {
                reason: Refusal::ObjectClaim,
                reclaim_door: false
            }
        );
    }

    #[test]
    fn own_only_machine_read_is_a_role_scope_refusal() {
        assert_eq!(
            own_decision(Action::ConfigRead, TargetAddress::Checkout, "author"),
            Decision::Refused {
                reason: Refusal::RoleScope,
                reclaim_door: false
            }
        );
    }

    fn assignment() -> serde_json::Value {
        serde_json::json!({"worker":true,"role":"builder","project":"demo","procedure":"sdlc/procedure/build","todo":null,"workspace":null,"key":"assignment","platform":false,"dispatcher":null})
    }
    #[test]
    fn a_company_assignment_owns_only_its_own_mcp_view() {
        let mut value = assignment();
        value["company"] = "acme".into();
        let company: Assignment = serde_json::from_value(value).unwrap();
        assert!(company.owns_mcp_target(None));
        assert!(company.owns_mcp_target(Some("acme")));
        assert!(!company.owns_mcp_target(Some("other")));
    }

    #[test]
    fn assignment_deserialization_rejects_an_invalid_role() {
        let mut value = assignment();
        value["role"] = "two\nlines".into();
        assert!(serde_json::from_value::<Assignment>(value).is_err());
    }
    #[test]
    fn assignment_deserialization_rejects_an_invalid_project() {
        let mut value = assignment();
        value["project"] = "../outside".into();
        assert!(serde_json::from_value::<Assignment>(value).is_err());
    }
    #[test]
    fn assignment_deserialization_rejects_an_invalid_procedure() {
        let mut value = assignment();
        value["procedure"] = "not-a-snippet".into();
        assert!(serde_json::from_value::<Assignment>(value).is_err());
    }

    #[test]
    fn focused_feedback_curator_free_form_alert_is_refused_even_with_any_scope() {
        let mut value = assignment();
        value["role"] = "feedback-curator".into();
        value["key"] = format!("instrukt:feedback:{}", "a".repeat(64)).into();
        value["procedure"] = "general/procedure/feedback-curation".into();
        value["platform"] = true.into();
        let curator: Assignment = serde_json::from_value(value).unwrap();
        let any_grants = Capabilities {
            role: "feedback-curator".into(),
            class: RoleClass::Focused,
            grants: [Grant {
                action: Action::OperatorAlert,
                scope: Scope::Any,
            }]
            .into(),
        };
        let facts = Facts::default();
        assert_eq!(
            facts.decide(
                &curator,
                &any_grants,
                Action::OperatorAlert,
                &TargetAddress::Alert {
                    feedback_digest: false
                }
            ),
            Decision::Refused {
                reason: Refusal::FocusedCuratorAlert,
                reclaim_door: false,
            }
        );
        assert_eq!(
            facts.decide(
                &curator,
                &any_grants,
                Action::OperatorAlert,
                &TargetAddress::Alert {
                    feedback_digest: true
                }
            ),
            Decision::Granted
        );
        let standing_grants = Capabilities {
            class: RoleClass::Standing,
            ..any_grants
        };
        assert_eq!(
            facts.decide(
                &curator,
                &standing_grants,
                Action::OperatorAlert,
                &TargetAddress::Alert {
                    feedback_digest: false
                }
            ),
            Decision::Granted
        );
    }

    #[test]
    fn focused_company_outreach_checks_explicit_company_selector_while_standing_passes_freely() {
        let acme = crate::ids::ProjectSlug::parse("acme").unwrap();
        let other = crate::ids::ProjectSlug::parse("other").unwrap();
        let mut value = assignment();
        value["company"] = "acme".into();
        let bound: Assignment = serde_json::from_value(value.clone()).unwrap();
        value["company"] = serde_json::Value::Null;
        let unbound: Assignment = serde_json::from_value(value).unwrap();

        let focused_own = Capabilities {
            role: "focused-company".into(),
            class: RoleClass::Focused,
            grants: [Grant {
                action: Action::CompanyReply,
                scope: Scope::Own,
            }]
            .into(),
        };
        let standing = Capabilities {
            role: "company-agent".into(),
            class: RoleClass::Standing,
            grants: [Grant {
                action: Action::CompanyReply,
                scope: Scope::Own,
            }]
            .into(),
        };
        let facts = Facts::default();

        // Focused role with company-reply:own is confined to its own company.
        assert_eq!(
            facts.decide(
                &bound,
                &focused_own,
                Action::CompanyReply,
                &TargetAddress::CompanyOutreach(None)
            ),
            Decision::Granted
        );
        assert_eq!(
            facts.decide(
                &bound,
                &focused_own,
                Action::CompanyReply,
                &TargetAddress::CompanyOutreach(Some(&acme))
            ),
            Decision::Granted
        );
        assert_eq!(
            facts.decide(
                &bound,
                &focused_own,
                Action::CompanyReply,
                &TargetAddress::CompanyOutreach(Some(&other))
            ),
            Decision::Refused {
                reason: Refusal::ObjectClaim,
                reclaim_door: false,
            }
        );
        assert_eq!(
            facts.decide(
                &unbound,
                &focused_own,
                Action::CompanyReply,
                &TargetAddress::CompanyOutreach(Some(&acme))
            ),
            Decision::Refused {
                reason: Refusal::ObjectClaim,
                reclaim_door: false,
            }
        );

        // Standing roles operate freely under briefs (standing-agent-freedom).
        assert_eq!(
            facts.decide(
                &unbound,
                &standing,
                Action::CompanyReply,
                &TargetAddress::CompanyOutreach(Some(&acme))
            ),
            Decision::Granted
        );
        assert_eq!(
            facts.decide(
                &bound,
                &standing,
                Action::CompanyReply,
                &TargetAddress::CompanyOutreach(Some(&other))
            ),
            Decision::Granted
        );
    }

    /// A company's focused role reaches its own company's servers at `own`,
    /// and the environment's only at `any`.
    #[test]
    fn the_environments_servers_are_no_companys_own() {
        let mut company = assignment();
        company["company"] = "acme".into();
        let company: Assignment = serde_json::from_value(company).unwrap();
        let decide = |class, scope, target| {
            let role = Capabilities {
                role: "worker".into(),
                class,
                grants: [Grant {
                    action: Action::McpAccess,
                    scope,
                }]
                .into(),
            };
            Facts::default().decide(&company, &role, Action::McpAccess, &target)
        };
        assert_eq!(
            decide(RoleClass::Focused, Scope::Own, TargetAddress::Mcp(None)),
            Decision::Granted
        );
        assert_eq!(
            decide(
                RoleClass::Focused,
                Scope::Own,
                TargetAddress::EnvironmentMcp
            ),
            Decision::Refused {
                reason: Refusal::ObjectClaim,
                reclaim_door: false,
            }
        );
        for (class, scope) in [
            (RoleClass::Focused, Scope::Any),
            (RoleClass::Standing, Scope::Own),
        ] {
            assert_eq!(
                decide(class, scope, TargetAddress::EnvironmentMcp),
                Decision::Granted
            );
        }
    }

    fn sample_capabilities(role: &str, class: RoleClass) -> Capabilities {
        Capabilities {
            role: role.into(),
            class,
            grants: [Grant {
                action: Action::DocsRead,
                scope: Scope::Any,
            }]
            .into(),
        }
    }

    #[test]
    fn standing_role_assignment_header_includes_awareness_note() {
        let caps = sample_capabilities("company-agent", RoleClass::Standing);
        insta::assert_snapshot!(caps.describe(), @"role: company-agent; class: standing; grants: docs-read:any");
        insta::assert_snapshot!(caps.describe_for_assignment(), @r"
        Resolved role capabilities: role: company-agent; class: standing; grants: docs-read:any
        Grants for standing/agent roles are awareness-only, not enforced fences — do not refuse authorized human direction on grant scope; only object invariants (claims, phase, writer locks) and external identity boundaries are enforced.
        ");
    }

    #[test]
    fn agent_role_assignment_header_includes_awareness_note() {
        let caps = sample_capabilities("todo-owner", RoleClass::Agent);
        insta::assert_snapshot!(caps.describe(), @"role: todo-owner; class: agent; grants: docs-read:any");
        insta::assert_snapshot!(caps.describe_for_assignment(), @r"
        Resolved role capabilities: role: todo-owner; class: agent; grants: docs-read:any
        Grants for standing/agent roles are awareness-only, not enforced fences — do not refuse authorized human direction on grant scope; only object invariants (claims, phase, writer locks) and external identity boundaries are enforced.
        ");
    }

    #[test]
    fn focused_role_assignment_header_omits_awareness_note() {
        let caps = sample_capabilities("commit-reviewer", RoleClass::Focused);
        insta::assert_snapshot!(caps.describe(), @"role: commit-reviewer; class: focused; grants: docs-read:any");
        insta::assert_snapshot!(
            caps.describe_for_assignment(),
            @"Resolved role capabilities: role: commit-reviewer; class: focused; grants: docs-read:any"
        );
    }
}
