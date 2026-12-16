//! Task-timing, task-authorization, and task-firing interface types shared
//! between the runner and work/workflow contexts (`task-timing`, `todos`).

use instrukt_core::ids::{RoleName, SessionRef, TodoId, TodoSlug};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::interfaces::{AuthorizedTaskPlan, ProjectRef, WorkInterfaceError};

/// Closed vocabulary of the timing basis under which a task occurrence was
/// reserved (`task-timing`, "Task and schedule").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskTimingBasis {
    Unscheduled,
    At,
    Cron,
}

impl TaskTimingBasis {
    pub fn from_schedule(schedule: Option<&TaskSchedule>) -> Self {
        match schedule {
            None => Self::Unscheduled,
            Some(TaskSchedule::At(_)) => Self::At,
            Some(TaskSchedule::Cron(_)) => Self::Cron,
        }
    }
}

/// Persisted authorization identity of a task-run binding (`todos`,
/// `task-timing`). Partial plan identities and legacy-with-plan states are
/// unrepresentable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskRunAuthorization {
    /// Reserved under an approved `task-plan` version in the preparer's conversation.
    Authorized {
        plan: AuthorizedTaskPlan,
        timing_basis: TaskTimingBasis,
    },
    /// Pre-change `task-runner` binding migrated forward at schema version 58.
    PriorExecutor,
}

/// Request to reserve a due task occurrence for its resolved preparing session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRunReservationRequest {
    pub occurrence: Timestamp,
    pub writer: SessionRef,
    pub role: RoleName,
    pub plan: AuthorizedTaskPlan,
    pub timing_basis: TaskTimingBasis,
}

/// Persisted task-run reservation bound to the immutable todo ID, occurrence,
/// exact preparing session, and authorized `task-plan` version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservedTaskRun {
    pub todo_id: TodoId,
    pub key: String,
    pub occurrence: Timestamp,
    pub writer: SessionRef,
    pub role: RoleName,
    pub plan: AuthorizedTaskPlan,
    pub timing_basis: TaskTimingBasis,
}

/// An active, claimed, unreleased task-run binding owned by work, used by
/// execution observation to reconstruct missing task watches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTaskBinding {
    pub todo: TodoSlug,
    pub role: RoleName,
    pub session: SessionRef,
}

/// The active unreleased binding work holds for `(project, todo, session)`,
/// carrying its semantic key and typed assignment kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSessionBinding {
    pub semantic_key: String,
    pub assignment: crate::interfaces::AssignmentKind,
}

/// Where a todo stands in the record (`work` domain, "Todo" lifecycle).
/// Declared once at the cross-context interface boundary alongside [`TodoKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Active,
    Iceboxed,
    /// A group parent outside the todo lifecycle.
    StructuralHolder,
    Delivered,
    /// Withdrawn, within its recovery window.
    Removed,
}

impl TodoStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Iceboxed => "iceboxed",
            Self::StructuralHolder => "structural_holder",
            Self::Delivered => "delivered",
            Self::Removed => "removed",
        }
    }
}

impl std::fmt::Display for TodoStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Work-owned standing of a task and occurrence checked before delivering or
/// reconciling a retained `kind = 'task'` wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskOccurrenceStanding {
    /// The occurrence already has a recorded `TaskOutcome` stamp.
    OutcomeRecorded,
    /// The todo no longer exists in the project.
    Missing,
    /// The todo is no longer active (e.g. delivered, removed, or iceboxed).
    Inactive { status: TodoStatus },
    /// The todo is currently claimed by a session.
    ClaimedBySession,
    /// The todo is active without a session claim (though prerequisites or a hold may defer pickup).
    Active,
}

/// A task's recorded schedule (`todos`, "Task schedule"; `task-timing`,
/// "Task and schedule").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskSchedule {
    /// One-off: an ISO-8601 instant with an offset.
    At(Timestamp),
    /// Recurring: five cron fields in the machine's local time zone.
    Cron(CronExpr),
}

/// A schedule value that is neither an instant nor `cron:<five fields>`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid schedule `{value}`: expected an ISO-8601 instant with an offset or `cron:<minute hour day month weekday>`"
)]
pub struct ScheduleError {
    pub value: String,
}

impl TaskSchedule {
    /// Parses the `--schedule <value>` form: an ISO-8601 instant with an
    /// offset for `at`, or `cron:<minute hour day month weekday>`. The
    /// empty value that clears a schedule is the caller's to handle.
    pub fn parse(value: &str) -> Result<Self, ScheduleError> {
        let refused = || ScheduleError {
            value: value.to_owned(),
        };
        match value.strip_prefix("cron:") {
            Some(fields) => CronExpr::parse(fields)
                .map(TaskSchedule::Cron)
                .map_err(|_| refused()),
            None => value
                .parse::<Timestamp>()
                .map(TaskSchedule::At)
                .map_err(|_| refused()),
        }
    }
}

/// Five cron fields: minute, hour, day of month, month, day of week. The
/// type guarantees the shape (five fields of cron characters); the
/// runner's due-time logic owns their meaning and ranges.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CronExpr(String);

impl CronExpr {
    /// Validates the shape of `fields` and normalizes the whitespace
    /// between them to one space.
    pub fn parse(fields: &str) -> Result<Self, ScheduleError> {
        let parts: Vec<&str> = fields.split_whitespace().collect();
        let well_formed = parts.len() == 5
            && parts.iter().all(|part| {
                part.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '*' | ',' | '-' | '/'))
            })
            && crate::timing::CronSpec::parse(fields).is_ok();
        if well_formed {
            Ok(Self(parts.join(" ")))
        } else {
            Err(ScheduleError {
                value: format!("cron:{fields}"),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CronExpr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CronExpr {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for CronExpr {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// A task's missed-run policy (`catch_up`), `once` by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatchUp {
    /// Missed occurrences result in one catch-up run.
    #[default]
    Once,
    /// Missed occurrences are skipped.
    Skip,
}

/// An unreleased task-run binding retained by work (`task-timing`,
/// "Occurrence identity and interrupted dispatch").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutstandingTaskRun {
    pub occurrence: Timestamp,
    pub semantic_key: String,
    pub session: Option<SessionRef>,
    pub role: RoleName,
    pub authorization: TaskRunAuthorization,
}

/// Resolution of the preparing conversation that owns a task's current
/// `task-plan` version (`todos`, "Task execution identity").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskPreparerStatus {
    /// Exact runtime-scoped session writer verified against any corresponding
    /// retained preparation binding.
    Resolved {
        session: SessionRef,
        role: Option<RoleName>,
    },
    /// No `task-plan` artifact or the current version's writer is not a session.
    Missing { reason: String },
    /// Retained preparation binding evidence contradicts the current version's
    /// writer (including prefix-divergent native IDs within the same runtime).
    Conflicting { reason: String },
    /// The current version's writer belongs to a different runtime than the
    /// selected `runner.runtime`.
    WrongRuntime {
        session: SessionRef,
        expected_runtime: String,
    },
    /// A preparation child or workspace role attempt is still open.
    StillOpen {
        role: RoleName,
        attempt: u64,
        session: Option<SessionRef>,
    },
}

/// What timing needs of a task: its optional schedule, missed-run policy,
/// last firing, outstanding reservation, and resolved preparer identity
/// (`task-timing`, "Task and schedule").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskTiming {
    pub todo_id: TodoId,
    pub schedule: Option<TaskSchedule>,
    pub catch_up: CatchUp,
    /// The latest `--task-firing-started` stamp; `None` when the task
    /// never fired.
    pub last_fired: Option<Firing>,
    /// An unreleased `AssignmentKind::Task` binding, if one is outstanding.
    pub outstanding: Option<OutstandingTaskRun>,
    /// Exact preparer resolution for the current `task-plan` version.
    pub preparer: TaskPreparerStatus,
}

/// One firing of a task as its stamps record it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Firing {
    /// The scheduled or fixed occurrence the firing executed.
    pub occurrence: Timestamp,
    /// When the firing started.
    pub started: Timestamp,
    /// The session recorded as the firing's actor, if any.
    pub session: Option<SessionRef>,
    /// The recorded `--task-outcome`; `None` while the firing is in flight
    /// or its execution never recorded one.
    pub outcome: Option<TaskOutcome>,
}

/// A recorded task execution result (`--task-outcome success|error`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "result")]
pub enum TaskOutcome {
    Success,
    Error { reason: Option<String> },
}

/// The runner's last-fired accounting and work-owned occurrence standing
/// (`task-timing`, "Task and schedule").
pub trait TaskFirings: Send + Sync {
    /// Records the `--task-firing-started` stamp for `occurrence` of task
    /// `todo`, attributed to the session that was started for it.
    fn record_firing_started(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        occurrence: Timestamp,
        session: &SessionRef,
    ) -> Result<(), WorkInterfaceError>;

    /// Reads work's standing for `todo` and `occurrence` (whether an outcome is
    /// already recorded, whether the todo is still active, and whether a
    /// session claim is held).
    fn task_occurrence_standing(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        occurrence: Timestamp,
    ) -> Result<TaskOccurrenceStanding, WorkInterfaceError>;
}
