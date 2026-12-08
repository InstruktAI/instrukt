//! Data types for `instrukt eval query <lens>` and shared behavioral counts.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::machine::MachineId;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::{Model, Tally};
use crate::activity::{
    ActionOutcome, EntryScope, GovernedAction, OutcomeCode, RuntimeActKind, RuntimeActStatus,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lens {
    Summary,
    Activity,
    Bypasses,
    Workspaces,
    Docs,
    Refusals,
}

impl Lens {
    pub const ALL: &'static [Self] = &[
        Self::Summary,
        Self::Activity,
        Self::Bypasses,
        Self::Workspaces,
        Self::Docs,
        Self::Refusals,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Activity => "activity",
            Self::Bypasses => "bypasses",
            Self::Workspaces => "workspaces",
            Self::Docs => "docs",
            Self::Refusals => "refusals",
        }
    }
}

impl fmt::Display for Lens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Lens {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|lens| lens.as_str() == value)
            .ok_or_else(|| {
                format!(
                    "unknown lens `{value}`; expected one of: summary, activity, bypasses, workspaces, docs, refusals"
                )
            })
    }
}

/// Home-level isolation boundary passed from the CLI composition root so
/// `instrukt-todos` stays decoupled from `instrukt-company`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeEvalScope {
    Operator,
    Company(ProjectSlug),
}

/// Grouping scope for query results; keeps projects, hosted companies, and
/// operator-level global actions strictly separate (never mixed or pooled).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "slug", rename_all = "snake_case")]
pub enum QueryScope {
    Project(ProjectSlug),
    Company(ProjectSlug),
    Global,
}

impl QueryScope {
    pub fn from_entry(scope: &EntryScope) -> Self {
        match scope {
            EntryScope::Project(slug) => Self::Project(slug.clone()),
            EntryScope::Company(slug) => Self::Company(slug.clone()),
            EntryScope::Global => Self::Global,
        }
    }

    pub fn heading(&self) -> String {
        match self {
            Self::Project(slug) => format!("Project {slug}"),
            Self::Company(slug) => format!("Company {slug}"),
            Self::Global => "Global".to_owned(),
        }
    }
}

/// Aggregate behavioral counts per `(scope, eval_fingerprint, model)`.
/// Shared by `eval query summary`, fleet answers (Task 7), and `eval report` (Task 8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BehaviorCounts {
    pub governed_actions: usize,
    pub refused_actions: usize,
    pub failed_actions: usize,
    /// Distinct sessions with captured runtime activity; `None` when runtime
    /// activity is unsupported/unavailable on every contributing computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_sessions: Option<usize>,
    /// Distinct sessions with runtime activity where no governed action
    /// preceded their first runtime act.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ungoverned_first_sessions: Option<usize>,
}

impl BehaviorCounts {
    pub fn refusal_rate(&self) -> Option<f64> {
        (self.governed_actions > 0)
            .then(|| self.refused_actions as f64 / self.governed_actions as f64)
    }

    pub fn failure_rate(&self) -> Option<f64> {
        (self.governed_actions > 0)
            .then(|| self.failed_actions as f64 / self.governed_actions as f64)
    }

    pub fn ungoverned_first_share(&self) -> Option<f64> {
        let total = self.runtime_sessions?;
        let ungoverned = self.ungoverned_first_sessions?;
        (total > 0).then(|| ungoverned as f64 / total as f64)
    }

    pub fn add_assign(&mut self, other: &Self) {
        self.governed_actions += other.governed_actions;
        self.refused_actions += other.refused_actions;
        self.failed_actions += other.failed_actions;
        match (self.runtime_sessions, other.runtime_sessions) {
            (Some(a), Some(b)) => self.runtime_sessions = Some(a + b),
            (None, Some(b)) => self.runtime_sessions = Some(b),
            (Some(_), None) | (None, None) => {}
        }
        match (
            self.ungoverned_first_sessions,
            other.ungoverned_first_sessions,
        ) {
            (Some(a), Some(b)) => self.ungoverned_first_sessions = Some(a + b),
            (None, Some(b)) => self.ungoverned_first_sessions = Some(b),
            (Some(_), None) | (None, None) => {}
        }
    }
}

/// Filter parameters for `instrukt eval query <lens>`.
#[derive(Debug, Clone)]
pub struct QueryFilter {
    pub since: Option<Timestamp>,
    pub window: Option<String>,
    pub project: Option<ProjectSlug>,
    pub company: Option<ProjectSlug>,
    pub model: Option<String>,
    pub computers: Vec<MachineId>,
    pub home_scope: HomeEvalScope,
}

impl QueryFilter {
    pub(crate) fn allows_scope(&self, scope: &QueryScope) -> bool {
        if let HomeEvalScope::Company(own) = &self.home_scope {
            return matches!(scope, QueryScope::Company(c) if c == own);
        }
        if let Some(proj) = &self.project {
            return matches!(scope, QueryScope::Project(p) if p == proj);
        }
        if let Some(comp) = &self.company {
            return matches!(scope, QueryScope::Company(c) if c == comp);
        }
        true
    }

    pub(crate) fn allows_window(&self, fp: Option<&str>) -> bool {
        match &self.window {
            None => true,
            Some(wanted) => fp == Some(wanted.as_str()),
        }
    }

    pub(crate) fn allows_model(&self, model: &Model) -> bool {
        let Some(needle) = &self.model else {
            return true;
        };
        let needle = needle.to_ascii_lowercase();
        match model {
            Model::Reported { model, version } => {
                let m = model.to_ascii_lowercase();
                let v = version.to_ascii_lowercase();
                let combined = format!("{m}/{v}");
                m == needle || v == needle || combined == needle || combined.contains(&needle)
            }
            Model::Unknown => needle == "unknown",
            Model::NoSession => needle == "no_session" || needle == "no-session",
            Model::Human => needle == "human",
        }
    }
}

/// Top-level result returned by `instrukt eval query <lens>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryResult {
    pub lens: Lens,
    pub generated: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<Timestamp>,
    pub limitations: Vec<String>,
    pub data: LensData,
}

/// Lens-specific structured payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LensData {
    Summary(SummaryData),
    Activity(ActivityData),
    Bypasses(BypassesData),
    Workspaces(WorkspacesData),
    Docs(DocsData),
    Refusals(RefusalsData),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryData {
    pub scopes: Vec<SummaryScopeGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryScopeGroup {
    pub scope: QueryScope,
    pub windows: Vec<SummaryWindow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryWindow {
    pub fingerprint: Option<String>,
    pub first: Timestamp,
    pub last: Timestamp,
    pub changed_by: Vec<(ProjectSlug, CommitSha)>,
    pub process_changed_from_previous: bool,
    pub model_changed_from_previous: bool,
    pub models: Vec<SummaryModelRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryModelRow {
    pub model: Model,
    pub delivery: Tally,
    pub behavior: BehaviorCounts,
    pub refusal_rate: Option<f64>,
    pub failure_rate: Option<f64>,
    pub ungoverned_first_share: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityData {
    pub groups: Vec<ActivityScopeGroup>,
    /// Individual governed actions on this computer (never pooled across fleet).
    pub entries: Vec<ActivityEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityScopeGroup {
    pub scope: QueryScope,
    pub counts: Vec<ActivityActionCount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityActionCount {
    pub action: GovernedAction,
    pub completed: usize,
    pub refused: usize,
    pub failed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityEntry {
    pub occurred_at: Timestamp,
    pub scope: QueryScope,
    pub session: Option<String>,
    pub role: Option<String>,
    pub model: Model,
    pub eval_fingerprint: Option<String>,
    pub action: GovernedAction,
    pub subject: Option<String>,
    pub outcome: ActionOutcome,
    pub code: Option<OutcomeCode>,
    pub result_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BypassesData {
    pub runtime_activity_available: bool,
    pub sessions: Vec<BypassSession>,
    /// Distinct local sessions with runtime activity that took no governed
    /// action at all (session attribution is excluded).
    pub sessions_with_no_governed_actions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BypassSession {
    pub session: String,
    pub scope: QueryScope,
    pub role: Option<String>,
    pub model: Model,
    pub eval_fingerprint: Option<String>,
    /// True only when this session took zero governed actions at all.
    pub no_governed_actions: bool,
    /// Ordered deduplicated governed action kinds that preceded this session's
    /// first runtime act of each `RuntimeActKind`.
    pub preceding_by_kind: BTreeMap<RuntimeActKind, Vec<GovernedAction>>,
    /// Compact runtime acts recorded for this session on this computer.
    pub acts: Vec<CompactRuntimeAct>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactRuntimeAct {
    pub kind: RuntimeActKind,
    pub target: Option<String>,
    pub status: RuntimeActStatus,
    pub exit_code: Option<i32>,
    pub occurred_at: Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspacesData {
    pub workspaces: Vec<WorkspaceReuseRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceReuseRow {
    pub scope: QueryScope,
    pub slug: String,
    pub title: String,
    pub status: String,
    pub governed_reads: usize,
    pub governed_updates: usize,
    pub runtime_file_acts: usize,
    pub distinct_sessions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocsData {
    pub current_fingerprint: Option<String>,
    pub scopes: Vec<DocsScopeGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocsScopeGroup {
    pub scope: QueryScope,
    pub windows: Vec<DocsWindow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocsWindow {
    pub fingerprint: Option<String>,
    pub is_current: bool,
    pub reads: Vec<DocReadCount>,
    /// Delivered published snippets with zero reads in this window; populated
    /// only when `is_current` is true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocReadCount {
    pub snippet: String,
    pub reads: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefusalsData {
    pub groups: Vec<RefusalGroupRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusalGroupRow {
    pub scope: QueryScope,
    pub action: GovernedAction,
    pub role: Option<String>,
    pub eval_fingerprint: Option<String>,
    pub outcome: ActionOutcome,
    pub code: Option<OutcomeCode>,
    pub count: usize,
}
