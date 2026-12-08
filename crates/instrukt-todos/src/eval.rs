//! The evaluation report (`project/instrukt/spec/feature/work/eval-report`):
//! delivery outcomes aggregated from the work record by project and
//! evaluation window, with the model a separate dimension inside each
//! window and human acts in a row of their own, rendered as HTML.
//!
//! What a computer reads, and how it words what limits a read, is
//! [`read`]'s. The report itself is pure: it is built from each project's
//! records as work makes them available, the per-commit fingerprint
//! records publication keeps, and the time range; the CLI writes the HTML
//! where the developer asked. Nothing is invented: a missing observation is
//! counted as missing and named as a limitation of the comparison it
//! affects.

mod _answer;
mod _coverage;
mod _html;
mod _pool;
mod _query;
mod _query_format;
mod _query_lenses;
mod _query_types;
mod _read;

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::machine::MachineId;
use instrukt_core::publication::EvalFingerprint;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::activity::{ActionOutcome, ActivitySnapshot};
use crate::evidence::{
    Actor, ApprovedBy, BuildVerdict, ModelProvenance, PreparationReview, ReviewVerdict, StampFact,
    StampRecord,
};
use crate::work::TodoRecord;

pub use _answer::{
    ANSWER_FORMAT, Answer, EvaluationAnswering, FleetDocWindowCounts, FleetLensCounts, ModelAnswer,
    ProjectAnswer, Request, SetAnswer, Unreadable, Wording, answer, answer_known, decode,
};
pub use _coverage::{Asked, Refused, covering, query_covering};
pub use _html::render_html;
pub use _pool::{Part, Pooling, pool};
pub use _query::{
    ActivityActionCount, ActivityData, ActivityEntry, ActivityScopeGroup, BehaviorCounts,
    BypassSession, BypassesData, CompactRuntimeAct, DocReadCount, DocsData, DocsWindow,
    HomeEvalScope, Lens, LensData, QueryFilter, QueryResult, QueryScope, RefusalGroupRow,
    RefusalsData, SummaryData, SummaryModelRow, SummaryScopeGroup, SummaryWindow,
    WorkspaceReuseRow, WorkspacesData, query_local,
};
pub use _query_format::render_query_text;
pub use _read::{Limitation, ProjectRead, Reading, Stored, Why, read};

/// One project as the report reads it.
#[derive(Debug, Clone)]
pub struct ProjectInput<'a> {
    pub project: ProjectSlug,
    /// The records available for it.
    pub records: &'a [TodoRecord],
    /// What limits its record: why it, or part of it, could not be read.
    pub limitations: Vec<String>,
}

/// What the report is built from.
#[derive(Debug, Clone, Copy)]
pub struct Inputs<'a> {
    /// Every project, in report order (the current one first).
    pub projects: &'a [ProjectInput<'a>],
    /// The fingerprint each published commit was recorded with.
    pub fingerprints: &'a [EvalFingerprint],
    /// The start of the history range, when one was asked for.
    pub since: Option<Timestamp>,
    /// When the report is made.
    pub now: Timestamp,
    /// Local activity snapshot (`None` when unreadable or not supplied).
    pub activity: Option<&'a ActivitySnapshot>,
    /// Whether this computer's selected runtime offers behavioral activity.
    pub runtime_activity_supported: bool,
    /// Home-level tenant isolation boundary.
    pub home_scope: &'a HomeEvalScope,
}

/// The evaluation report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub generated: Timestamp,
    pub since: Option<Timestamp>,
    /// Per project, in report order.
    pub projects: Vec<ProjectReport>,
    /// Per hosted company held on this computer, in slug order. Never pooled
    /// across computers or mixed with projects.
    pub companies: Vec<ProjectReport>,
    /// Operator-scope governed/runtime activity outside any project or company
    /// (present only in operator scope when such activity exists).
    pub global: Option<ProjectReport>,
    /// Limitations on every comparison in the report.
    pub limitations: Vec<String>,
    /// The computers whose answers the report holds; empty for a report
    /// covering only this computer.
    pub computers: Vec<ReportComputer>,
    /// Whether its windows are pooled by eval set across computers, listed
    /// with no sequence claimed between them.
    pub pooled: bool,
}

/// A computer whose answer a pooled report holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportComputer {
    pub computer: MachineId,
    /// Whether it is the computer the report was made on.
    pub this: bool,
}

impl Report {
    /// Whether no recorded evidence entered the report.
    pub fn is_empty(&self) -> bool {
        self.projects.iter().all(|p| p.windows.is_empty())
            && self.companies.iter().all(|c| c.windows.is_empty())
            && self.global.as_ref().is_none_or(|g| g.windows.is_empty())
    }
}

/// One project's outcomes, window by window, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectReport {
    pub project: ProjectSlug,
    pub windows: Vec<Window>,
    pub limitations: Vec<String>,
}

/// One evaluation window: the stamps recorded under one eval fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// The fingerprint; `None` for stamps that copied none.
    pub fingerprint: Option<String>,
    /// The first and last stamp in the window.
    pub first: Timestamp,
    pub last: Timestamp,
    /// The published commits that changed the eval set to this one.
    pub changed_by: Vec<(ProjectSlug, CommitSha)>,
    /// Outcomes per model, in model order; human acts last.
    pub models: Vec<ModelRow>,
    /// Limitations on this window's comparison.
    pub limitations: Vec<String>,
}

/// Who produced a stamp: a model as recorded, or a human.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Model {
    Reported {
        model: String,
        version: String,
    },
    /// An agent session whose runtime could not say.
    Unknown,
    /// An agent act recorded outside an agent session.
    NoSession,
    /// A human act: outside the model dimension.
    Human,
}

/// One row's outcomes within a window (`eval-report`, "Outcome measures").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    /// Todos with a stamp in the window.
    pub todos: usize,
    pub stamps: usize,
    /// Review verdicts: approving, and not approving (`needs_work`,
    /// `changes_requested`) — counted here and nowhere else.
    pub approved: usize,
    pub not_approved: usize,
    /// Distinct reviews (todo and review phase) and their rounds, one per
    /// verdict.
    pub reviews: usize,
    pub rounds: usize,
    /// Distinct findings reports the verdicts bound.
    pub findings: usize,
    /// Kickbacks and approvers' requests for changes.
    pub returns: usize,
    /// Stamps marked human-involved, human approvals, change requests, and
    /// acts of a person or GitHub actor.
    pub human: usize,
}

impl std::ops::AddAssign<&Tally> for Tally {
    fn add_assign(&mut self, other: &Tally) {
        self.todos += other.todos;
        self.stamps += other.stamps;
        self.approved += other.approved;
        self.not_approved += other.not_approved;
        self.reviews += other.reviews;
        self.rounds += other.rounds;
        self.findings += other.findings;
        self.returns += other.returns;
        self.human += other.human;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRow {
    pub model: Model,
    pub tally: Tally,
    pub behavior: Option<BehaviorCounts>,
}

/// Builds the report from `inputs`.
pub fn report(inputs: Inputs<'_>) -> Report {
    let mut limitations = Vec::new();
    if let Some(since) = inputs.since {
        limitations.push(outside_range(since));
    }
    let changes = change_points(inputs.fingerprints);
    if changes.untimed > 0 {
        limitations.push(_read::untimed(changes.untimed));
    }

    let activity_by_scope = inputs
        .activity
        .map(|snap| collect_activity_events(snap, inputs.runtime_activity_supported, inputs.since));
    let activity_present = inputs.activity.is_some();

    let (projects, companies, global) = match inputs.home_scope {
        HomeEvalScope::Operator => {
            let mut seen_projects: BTreeSet<ProjectSlug> = BTreeSet::new();
            let mut projects: Vec<ProjectReport> = inputs
                .projects
                .iter()
                .map(|input| {
                    seen_projects.insert(input.project.clone());
                    let stamps: Vec<(&TodoRecord, &StampRecord)> = input
                        .records
                        .iter()
                        .flat_map(|record| record.stamps.iter().map(move |stamp| (record, stamp)))
                        .filter(|(_, stamp)| inputs.since.is_none_or(|since| stamp.at >= since))
                        .collect();
                    let events = activity_by_scope
                        .as_ref()
                        .and_then(|m| m.get(&QueryScope::Project(input.project.clone())))
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    ProjectReport {
                        project: input.project.clone(),
                        windows: windows(
                            &stamps,
                            events,
                            &changes,
                            activity_present,
                            inputs.runtime_activity_supported,
                        ),
                        limitations: input.limitations.clone(),
                    }
                })
                .collect();

            let mut companies = Vec::new();
            let mut global = None;
            if let Some(by_scope) = &activity_by_scope {
                for (scope, events) in by_scope {
                    match scope {
                        QueryScope::Project(slug) => {
                            if seen_projects.contains(slug) {
                                continue;
                            }
                            let wins = windows(
                                &[],
                                events,
                                &changes,
                                activity_present,
                                inputs.runtime_activity_supported,
                            );
                            if !wins.is_empty() {
                                projects.push(ProjectReport {
                                    project: slug.clone(),
                                    windows: wins,
                                    limitations: Vec::new(),
                                });
                            }
                        }
                        QueryScope::Company(slug) => {
                            let wins = windows(
                                &[],
                                events,
                                &changes,
                                activity_present,
                                inputs.runtime_activity_supported,
                            );
                            if !wins.is_empty() {
                                companies.push(ProjectReport {
                                    project: slug.clone(),
                                    windows: wins,
                                    limitations: Vec::new(),
                                });
                            }
                        }
                        QueryScope::Global => {
                            let wins = windows(
                                &[],
                                events,
                                &changes,
                                activity_present,
                                inputs.runtime_activity_supported,
                            );
                            if !wins.is_empty()
                                && let Ok(slug) = ProjectSlug::parse("global")
                            {
                                global = Some(ProjectReport {
                                    project: slug,
                                    windows: wins,
                                    limitations: Vec::new(),
                                });
                            }
                        }
                    }
                }
            }
            (projects, companies, global)
        }
        HomeEvalScope::Company(own) => {
            let mut companies = Vec::new();
            if let Some(events) = activity_by_scope
                .as_ref()
                .and_then(|m| m.get(&QueryScope::Company(own.clone())))
            {
                let wins = windows(
                    &[],
                    events,
                    &changes,
                    activity_present,
                    inputs.runtime_activity_supported,
                );
                if !wins.is_empty() {
                    companies.push(ProjectReport {
                        project: own.clone(),
                        windows: wins,
                        limitations: Vec::new(),
                    });
                }
            }
            (Vec::new(), companies, None)
        }
    };

    let mut made = Report {
        generated: inputs.now,
        since: inputs.since,
        projects,
        companies,
        global,
        limitations,
        computers: Vec::new(),
        pooled: false,
    };
    if activity_present && !inputs.runtime_activity_supported && !made.is_empty() {
        made.limitations
            .push(Limitation::RuntimeActivityUnavailable.local());
    }
    made
}

/// Builds local-only `companies` and `global` sections from an operator
/// computer's own `ActivitySnapshot` so a pooled report still displays this
/// computer's hosted companies and global activity separately without pooling
/// them across the fleet.
pub(crate) fn local_non_project_sections(
    reading: &Reading,
    since: Option<Timestamp>,
) -> (Vec<ProjectReport>, Option<ProjectReport>) {
    let Ok(snap) = &reading.activity else {
        return (Vec::new(), None);
    };
    let changes = match &reading.fingerprints {
        Ok(fps) => change_points(fps),
        Err(_) => change_points(&[]),
    };
    let by_scope = collect_activity_events(snap, reading.runtime_activity_supported, since);
    let mut companies = Vec::new();
    let mut global = None;
    for (scope, events) in &by_scope {
        match scope {
            QueryScope::Company(slug) => {
                let wins = windows(
                    &[],
                    events,
                    &changes,
                    true,
                    reading.runtime_activity_supported,
                );
                if !wins.is_empty() {
                    companies.push(ProjectReport {
                        project: slug.clone(),
                        windows: wins,
                        limitations: Vec::new(),
                    });
                }
            }
            QueryScope::Global => {
                let wins = windows(
                    &[],
                    events,
                    &changes,
                    true,
                    reading.runtime_activity_supported,
                );
                if !wins.is_empty()
                    && let Ok(slug) = ProjectSlug::parse("global")
                {
                    global = Some(ProjectReport {
                        project: slug,
                        windows: wins,
                        limitations: Vec::new(),
                    });
                }
            }
            QueryScope::Project(_) => {}
        }
    }
    (companies, global)
}

#[derive(Debug, Clone)]
enum ActivityEvent {
    Governed {
        at: Timestamp,
        fingerprint: Option<String>,
        model: Model,
        outcome: ActionOutcome,
    },
    RuntimeSession {
        first_act: Timestamp,
        last_act: Timestamp,
        fingerprint: Option<String>,
        model: Model,
        ungoverned_first: bool,
    },
}

impl ActivityEvent {
    fn at(&self) -> Timestamp {
        match self {
            Self::Governed { at, .. } => *at,
            Self::RuntimeSession { first_act, .. } => *first_act,
        }
    }

    fn last_at(&self) -> Timestamp {
        match self {
            Self::Governed { at, .. } => *at,
            Self::RuntimeSession { last_act, .. } => *last_act,
        }
    }

    fn fingerprint(&self) -> Option<&str> {
        match self {
            Self::Governed { fingerprint, .. } | Self::RuntimeSession { fingerprint, .. } => {
                fingerprint.as_deref()
            }
        }
    }
}

fn collect_activity_events(
    snap: &ActivitySnapshot,
    runtime_supported: bool,
    since: Option<Timestamp>,
) -> BTreeMap<QueryScope, Vec<ActivityEvent>> {
    let sessions = _query::index_sessions(snap);
    let mut by_scope: BTreeMap<QueryScope, Vec<ActivityEvent>> = BTreeMap::new();

    let mut earliest_governed: BTreeMap<&str, Timestamp> = BTreeMap::new();
    for row in &snap.governed_actions {
        if let Some(sid) = row.session_id.as_deref() {
            earliest_governed
                .entry(sid)
                .and_modify(|ts| *ts = (*ts).min(row.occurred_at))
                .or_insert(row.occurred_at);
        }
    }

    for row in &snap.governed_actions {
        if since.is_some_and(|s| row.occurred_at < s) {
            continue;
        }
        let scope = QueryScope::from_entry(&row.scope);
        let model = _query::governed_row_model(row, &sessions);
        by_scope
            .entry(scope)
            .or_default()
            .push(ActivityEvent::Governed {
                at: row.occurred_at,
                fingerprint: row.eval_fingerprint.clone(),
                model,
                outcome: row.outcome,
            });
    }

    if runtime_supported {
        let mut acts_by_session: BTreeMap<&str, (Timestamp, Timestamp)> = BTreeMap::new();
        for act in &snap.runtime_acts {
            if since.is_some_and(|s| act.occurred_at < s) {
                continue;
            }
            acts_by_session
                .entry(act.session_id.as_str())
                .and_modify(|(first, last)| {
                    *first = (*first).min(act.occurred_at);
                    *last = (*last).max(act.occurred_at);
                })
                .or_insert((act.occurred_at, act.occurred_at));
        }
        for (sid, (first_act, last_act)) in acts_by_session {
            let (scope, fp, model) = match sessions.get(sid) {
                Some(meta) => (
                    meta.scope.clone(),
                    meta.eval_fingerprint.clone(),
                    meta.model.clone(),
                ),
                None => (QueryScope::Global, None, Model::Unknown),
            };
            let ungoverned_first = earliest_governed
                .get(sid)
                .is_none_or(|g_at| *g_at > first_act);
            by_scope
                .entry(scope)
                .or_default()
                .push(ActivityEvent::RuntimeSession {
                    first_act,
                    last_act,
                    fingerprint: fp,
                    model,
                    ungoverned_first,
                });
        }
    }

    by_scope
}

/// The limitation of a report whose range starts at `since`.
fn outside_range(since: Timestamp) -> String {
    format!(
        "History before {} is outside the requested range.",
        day(since)
    )
}

/// The limitation of a window whose stamps copied no eval fingerprint.
const UNFINGERPRINTED: &str = "These stamps copied no eval fingerprint: they were recorded before any publication, so their process-document set is unknown.";

/// The limitation of a window whose eval set was recorded with a commit of
/// unknown time.
const ORDER_UNKNOWN: &str = "A published commit recorded with this eval set carries no recording time: the order of its commits is unknown, so the one that set it is not named.";

/// The limitation counting a window's stamps or activity by agent sessions
/// whose runtime did not report its model; `None` when there are none.
fn unknown_model(models: &[ModelRow]) -> Option<String> {
    let unknown_stamps: usize = models
        .iter()
        .filter(|row| row.model == Model::Unknown)
        .map(|row| row.tally.stamps)
        .sum();
    if unknown_stamps > 0 {
        return Some(format!(
            "{unknown_stamps} stamp{} by an agent session whose runtime did not report its model.",
            if unknown_stamps == 1 { "" } else { "s" }
        ));
    }
    let has_unknown_activity = models.iter().any(|row| {
        row.model == Model::Unknown
            && row
                .behavior
                .as_ref()
                .is_some_and(|b| b.governed_actions > 0 || b.runtime_sessions.unwrap_or(0) > 0)
    });
    has_unknown_activity.then(|| {
        "Some activity in this window came from an agent session whose model was not reported."
            .to_owned()
    })
}

/// Where the eval set changed, from the timed fingerprint records in time
/// order across every project: each record whose fingerprint differs from
/// the one recorded before it, with its time.
struct ChangePoints {
    by_fingerprint: BTreeMap<String, Vec<(Timestamp, ProjectSlug, CommitSha)>>,
    /// Fingerprints with at least one record of unknown time: their order,
    /// and so the commit that set them, is unknown.
    untimed_fingerprints: BTreeSet<String>,
    untimed: usize,
}

fn change_points(fingerprints: &[EvalFingerprint]) -> ChangePoints {
    let mut timed: Vec<(Timestamp, &EvalFingerprint)> = fingerprints
        .iter()
        .filter_map(|f| f.recorded_at.map(|at| (at, f)))
        .collect();
    timed.sort_by(|a, b| (a.0, &a.1.commit).cmp(&(b.0, &b.1.commit)));
    let mut by_fingerprint: BTreeMap<String, Vec<(Timestamp, ProjectSlug, CommitSha)>> =
        BTreeMap::new();
    let mut previous: Option<&str> = None;
    for (at, record) in timed {
        if previous != Some(record.fingerprint.as_str()) {
            by_fingerprint
                .entry(record.fingerprint.clone())
                .or_default()
                .push((at, record.project.clone(), record.commit.clone()));
        }
        previous = Some(record.fingerprint.as_str());
    }
    let untimed: Vec<&EvalFingerprint> = fingerprints
        .iter()
        .filter(|f| f.recorded_at.is_none())
        .collect();
    ChangePoints {
        by_fingerprint,
        untimed_fingerprints: untimed.iter().map(|f| f.fingerprint.clone()).collect(),
        untimed: untimed.len(),
    }
}

impl ChangePoints {
    /// The commit that set eval set `fingerprint` for a period starting at
    /// `first`: its latest change point at or before then. `None` when the
    /// order is unknown or no such commit is recorded.
    fn setting(&self, fingerprint: &str, first: Timestamp) -> Option<(ProjectSlug, CommitSha)> {
        if self.untimed_fingerprints.contains(fingerprint) {
            return None;
        }
        self.by_fingerprint
            .get(fingerprint)?
            .iter()
            .rev()
            .find(|(at, _, _)| *at <= first)
            .map(|(_, project, commit)| (project.clone(), commit.clone()))
    }
}

enum TimedEvidence<'a> {
    Stamp(&'a TodoRecord, &'a StampRecord),
    Activity(&'a ActivityEvent),
}

impl<'a> TimedEvidence<'a> {
    fn at(&self) -> Timestamp {
        match self {
            Self::Stamp(_, s) => s.at,
            Self::Activity(e) => e.at(),
        }
    }

    fn last_at(&self) -> Timestamp {
        match self {
            Self::Stamp(_, s) => s.at,
            Self::Activity(e) => e.last_at(),
        }
    }

    fn fingerprint(&self) -> Option<&str> {
        match self {
            Self::Stamp(_, s) => s.eval_fingerprint.as_deref(),
            Self::Activity(e) => e.fingerprint(),
        }
    }
}

/// The scope's stamps and activity grouped into windows in time order: each
/// window a period in which every entry copied the same eval fingerprint. A
/// set that changes and is later restored starts a window of its own each time.
fn windows(
    stamps: &[(&TodoRecord, &StampRecord)],
    activity: &[ActivityEvent],
    changes: &ChangePoints,
    activity_present: bool,
    runtime_supported: bool,
) -> Vec<Window> {
    let mut ordered: Vec<TimedEvidence<'_>> = Vec::with_capacity(stamps.len() + activity.len());
    for &(record, stamp) in stamps {
        ordered.push(TimedEvidence::Stamp(record, stamp));
    }
    for event in activity {
        ordered.push(TimedEvidence::Activity(event));
    }
    ordered.sort_by(|a, b| {
        a.at()
            .cmp(&b.at())
            .then_with(|| a.fingerprint().cmp(&b.fingerprint()))
    });

    let mut periods: Vec<Vec<TimedEvidence<'_>>> = Vec::new();
    for entry in ordered {
        match periods.last_mut() {
            Some(period)
                if period.last().map(TimedEvidence::fingerprint) == Some(entry.fingerprint()) =>
            {
                period.push(entry);
            }
            _ => periods.push(vec![entry]),
        }
    }
    periods
        .into_iter()
        .filter_map(|period| window(&period, changes, activity_present, runtime_supported))
        .collect()
}

/// One period's window.
fn window(
    period: &[TimedEvidence<'_>],
    changes: &ChangePoints,
    activity_present: bool,
    runtime_supported: bool,
) -> Option<Window> {
    let opening = period.first()?;
    let fingerprint = opening.fingerprint().map(str::to_owned);
    let first = period.iter().map(TimedEvidence::at).min()?;
    let last = period.iter().map(TimedEvidence::last_at).max()?;
    let order_unknown = fingerprint
        .as_deref()
        .is_some_and(|f| changes.untimed_fingerprints.contains(f));
    let changed_by: Vec<(ProjectSlug, CommitSha)> = fingerprint
        .as_deref()
        .and_then(|f| changes.setting(f, first))
        .into_iter()
        .collect();
    let models = rows(period, activity_present, runtime_supported);
    let mut limitations = Vec::new();
    match &fingerprint {
        None => limitations.push(UNFINGERPRINTED.to_owned()),
        Some(_) if order_unknown => limitations.push(ORDER_UNKNOWN.to_owned()),
        Some(_) if changed_by.is_empty() => limitations.push(
            "No published commit on this computer is recorded setting this eval set before this window: the commit that set it is unknown here."
                .to_owned(),
        ),
        Some(_) => {}
    }
    limitations.extend(unknown_model(&models));
    Some(Window {
        fingerprint,
        first,
        last,
        changed_by,
        models,
        limitations,
    })
}

/// The window's outcomes and behavior measures per model, and the human row.
fn rows(
    period: &[TimedEvidence<'_>],
    activity_present: bool,
    runtime_supported: bool,
) -> Vec<ModelRow> {
    let mut stamps_by_model: BTreeMap<Model, Vec<(&TodoRecord, &StampRecord)>> = BTreeMap::new();
    let mut behavior_by_model: BTreeMap<Model, BehaviorCounts> = BTreeMap::new();
    let mut all_models: BTreeSet<Model> = BTreeSet::new();

    for item in period {
        match item {
            TimedEvidence::Stamp(record, stamp) => {
                let model = model_of(stamp);
                all_models.insert(model.clone());
                stamps_by_model
                    .entry(model)
                    .or_default()
                    .push((record, stamp));
            }
            TimedEvidence::Activity(event) => {
                match event {
                    ActivityEvent::Governed { model, outcome, .. } => {
                        all_models.insert(model.clone());
                        let counts = behavior_by_model.entry(model.clone()).or_insert_with(|| {
                            BehaviorCounts {
                                runtime_sessions: runtime_supported.then_some(0),
                                ungoverned_first_sessions: runtime_supported.then_some(0),
                                ..BehaviorCounts::default()
                            }
                        });
                        counts.governed_actions += 1;
                        match outcome {
                            ActionOutcome::Completed => {}
                            ActionOutcome::Refused => counts.refused_actions += 1,
                            ActionOutcome::Failed => counts.failed_actions += 1,
                        }
                    }
                    ActivityEvent::RuntimeSession {
                        model,
                        ungoverned_first,
                        ..
                    } => {
                        all_models.insert(model.clone());
                        let counts = behavior_by_model.entry(model.clone()).or_insert_with(|| {
                            BehaviorCounts {
                                runtime_sessions: runtime_supported.then_some(0),
                                ungoverned_first_sessions: runtime_supported.then_some(0),
                                ..BehaviorCounts::default()
                            }
                        });
                        *counts.runtime_sessions.get_or_insert(0) += 1;
                        if *ungoverned_first {
                            *counts.ungoverned_first_sessions.get_or_insert(0) += 1;
                        }
                    }
                }
            }
        }
    }

    all_models
        .into_iter()
        .map(|model| {
            let row_tally = stamps_by_model
                .get(&model)
                .map(|s| tally(s))
                .unwrap_or_default();
            let behavior = if activity_present {
                Some(
                    behavior_by_model
                        .remove(&model)
                        .unwrap_or_else(|| BehaviorCounts {
                            runtime_sessions: runtime_supported.then_some(0),
                            ungoverned_first_sessions: runtime_supported.then_some(0),
                            ..BehaviorCounts::default()
                        }),
                )
            } else {
                None
            };
            ModelRow {
                model,
                tally: row_tally,
                behavior,
            }
        })
        .collect()
}

fn model_of(stamp: &StampRecord) -> Model {
    if human_act(stamp) {
        return Model::Human;
    }
    match (&stamp.model, stamp.model_provenance) {
        (Some(identity), _) => Model::Reported {
            model: identity.model.clone(),
            version: identity.version.clone(),
        },
        (None, ModelProvenance::OutsideSession) => Model::NoSession,
        (None, _) => Model::Unknown,
    }
}

/// A human's own act: a human approval (whatever session stated it), an
/// approver's change request, or an act of a person or GitHub actor.
fn human_act(stamp: &StampRecord) -> bool {
    matches!(
        stamp.fact,
        StampFact::Approval {
            by: ApprovedBy::Human,
            ..
        } | StampFact::ChangesRequested { .. }
    ) || matches!(stamp.actor, Actor::Person { .. } | Actor::GitHub { .. })
}

/// The review a verdict belongs to, within its todo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ReviewKey {
    Preparation(PreparationReview),
    Build,
}

fn tally(stamps: &[(&TodoRecord, &StampRecord)]) -> Tally {
    let mut todos = BTreeSet::new();
    let mut reviews = std::collections::HashSet::new();
    let mut findings = BTreeSet::new();
    let mut tally = Tally {
        stamps: stamps.len(),
        ..Tally::default()
    };
    for (record, stamp) in stamps {
        todos.insert(&record.id);
        let verdict = match &stamp.fact {
            StampFact::PreparationVerdict {
                phase,
                verdict,
                report,
                ..
            } => Some((
                ReviewKey::Preparation(*phase),
                *verdict == ReviewVerdict::Approve,
                report,
            )),
            StampFact::BuildVerdict {
                verdict, report, ..
            } => Some((ReviewKey::Build, *verdict == BuildVerdict::Approve, report)),
            _ => None,
        };
        if let Some((phase, approved, report)) = verdict {
            tally.rounds += 1;
            if approved {
                tally.approved += 1;
            } else {
                tally.not_approved += 1;
            }
            reviews.insert((&record.id, phase));
            findings.insert((&record.id, report));
        }
        if matches!(
            stamp.fact,
            StampFact::Kickback { .. } | StampFact::ChangesRequested { .. }
        ) {
            tally.returns += 1;
        }
        if stamp.human_involved == Some(true) || human_act(stamp) {
            tally.human += 1;
        }
    }
    tally.todos = todos.len();
    tally.reviews = reviews.len();
    tally.findings = findings.len();
    tally
}

pub(super) fn day(at: Timestamp) -> String {
    at.strftime("%Y-%m-%d").to_string()
}

pub(super) fn minute(at: Timestamp) -> String {
    at.strftime("%Y-%m-%d %H:%M UTC").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{ApprovalGate, ContentDigest, ModelIdentity};
    use crate::work::TodoId;
    use instrukt_core::ids::{SessionRef, TodoSlug};
    use instrukt_runner::interfaces::{CatchUp, TodoKind};

    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_second(1_900_000_000 + seconds).unwrap()
    }

    fn stamp(seconds: i64, fact: StampFact, fingerprint: &str, model: Option<&str>) -> StampRecord {
        StampRecord {
            source_comment_key: None,
            fact,
            at: at(seconds),
            actor: Actor::Session(SessionRef::parse("agent-cli:s1").unwrap()),
            model: model.map(|m| ModelIdentity {
                model: m.into(),
                version: "1".into(),
            }),
            eval_fingerprint: Some(fingerprint.into()),
            role: None,
            human_involved: None,
            sequence: 0,
            model_provenance: if model.is_some() {
                ModelProvenance::Reported
            } else {
                ModelProvenance::Unknown
            },
        }
    }

    fn verdict(verdict: ReviewVerdict, report: &str) -> StampFact {
        StampFact::PreparationVerdict {
            phase: PreparationReview::PrdReview,
            verdict,
            target: ContentDigest::new("prd"),
            report: ContentDigest::new(report),
        }
    }

    fn record(fill: char, stamps: Vec<StampRecord>) -> TodoRecord {
        TodoRecord {
            schema: 1,
            id: TodoId::parse(&fill.to_string().repeat(32)).unwrap(),
            project: demo(),
            slug: TodoSlug::parse("depth").unwrap(),
            prior_slugs: Vec::new(),
            kind: TodoKind::Feature,
            status: crate::evidence::TodoStatus::Active,
            created: at(0),
            created_by: Actor::Person { name: "dev".into() },
            human_involved: None,
            revision: 1,
            sequence: 0,
            artifacts: Vec::new(),
            stamps,
            claim: None,
            bindings: Vec::new(),
            hold: None,
            hold_history: Vec::new(),
            label_actions: Vec::new(),
            after: Vec::new(),
            group: None,
            schedule: None,
            catch_up: CatchUp::Once,
            agent: None,
            branch: None,
            delivery: None,
            removal: None,
        }
    }

    fn demo() -> ProjectSlug {
        ProjectSlug::parse("demo").unwrap()
    }

    fn of(records: &[TodoRecord]) -> Vec<ProjectInput<'_>> {
        vec![ProjectInput {
            project: demo(),
            records,
            limitations: Vec::new(),
        }]
    }

    static OPERATOR: HomeEvalScope = HomeEvalScope::Operator;

    fn inputs<'a>(projects: &'a [ProjectInput<'a>]) -> Inputs<'a> {
        Inputs {
            projects,
            fingerprints: &[],
            since: None,
            now: at(100),
            activity: None,
            runtime_activity_supported: false,
            home_scope: &OPERATOR,
        }
    }

    fn published(fingerprint: &str, fill: char, recorded: Option<i64>) -> EvalFingerprint {
        EvalFingerprint {
            fingerprint: fingerprint.into(),
            snippets: 1,
            prose: None,
            units: None,
            project: ProjectSlug::parse("flows").unwrap(),
            commit: CommitSha::parse(&fill.to_string().repeat(40)).unwrap(),
            recorded_at: recorded.map(at),
        }
    }

    fn reported(name: &str) -> Model {
        Model::Reported {
            model: name.into(),
            version: "1".into(),
        }
    }

    #[test]
    fn windows_follow_the_fingerprint_and_models_stay_a_separate_dimension() {
        let records = [record(
            'a',
            vec![
                stamp(1, verdict(ReviewVerdict::NeedsWork, "r1"), "f1", Some("m1")),
                stamp(2, verdict(ReviewVerdict::Approve, "r2"), "f2", Some("m1")),
                stamp(3, verdict(ReviewVerdict::Approve, "r3"), "f2", Some("m2")),
            ],
        )];
        let projects = of(&records);
        let report = report(inputs(&projects));
        let shape: Vec<(Option<&str>, Vec<&Model>)> = report.projects[0]
            .windows
            .iter()
            .map(|w| {
                (
                    w.fingerprint.as_deref(),
                    w.models.iter().map(|r| &r.model).collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (Some("f1"), vec![&reported("m1")]),
                (Some("f2"), vec![&reported("m1"), &reported("m2")])
            ]
        );
    }

    #[test]
    fn a_needs_work_round_is_a_verdict_not_also_a_return_for_repair() {
        let mut kickback = stamp(
            4,
            StampFact::Kickback {
                reason: "scope".into(),
                input: ContentDigest::new("in"),
                invalidated_plan: None,
                invalidated_reviews: Vec::new(),
            },
            "f1",
            Some("m1"),
        );
        kickback.human_involved = Some(true);
        let records = [record(
            'a',
            vec![
                stamp(1, verdict(ReviewVerdict::NeedsWork, "r1"), "f1", Some("m1")),
                stamp(2, verdict(ReviewVerdict::Approve, "r2"), "f1", Some("m1")),
                kickback,
            ],
        )];
        let projects = of(&records);
        let tally = report(inputs(&projects)).projects[0].windows[0].models[0]
            .tally
            .clone();
        assert_eq!(
            tally,
            Tally {
                todos: 1,
                stamps: 3,
                approved: 1,
                not_approved: 1,
                reviews: 1,
                rounds: 2,
                findings: 2,
                returns: 1,
                human: 1,
            }
        );
    }

    #[test]
    fn a_human_approval_stated_in_a_session_is_in_the_human_row() {
        let approval = stamp(
            2,
            StampFact::Approval {
                gate: ApprovalGate::Prd,
                by: ApprovedBy::Human,
                target: ContentDigest::new("prd"),
                carried_from: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            "f1",
            None,
        );
        let records = [record(
            'a',
            vec![
                stamp(1, verdict(ReviewVerdict::Approve, "r1"), "f1", Some("m1")),
                approval,
            ],
        )];
        let projects = of(&records);
        // The eval set's change is known, so any limitation would be the
        // model's.
        let fingerprints = [published("f1", 'a', Some(0))];
        let window = report(Inputs {
            fingerprints: &fingerprints,
            ..inputs(&projects)
        })
        .projects[0]
            .windows[0]
            .clone();
        let models: Vec<Model> = window.models.iter().map(|r| r.model.clone()).collect();
        assert_eq!(models, vec![reported("m1"), Model::Human]);
        assert!(window.limitations.is_empty(), "no unknown model");
    }

    #[test]
    fn stamps_before_the_range_are_left_out() {
        let records = [record(
            'a',
            vec![
                stamp(1, verdict(ReviewVerdict::NeedsWork, "r1"), "f1", Some("m1")),
                stamp(5, verdict(ReviewVerdict::Approve, "r2"), "f1", Some("m1")),
            ],
        )];
        let projects = of(&records);
        let report = report(Inputs {
            since: Some(at(3)),
            ..inputs(&projects)
        });
        let window = &report.projects[0].windows[0];
        assert_eq!((window.models[0].tally.rounds, window.first), (1, at(5)));
    }

    #[test]
    fn no_recorded_work_is_an_empty_report_that_still_lists_each_project() {
        let projects = of(&[]);
        let report = report(inputs(&projects));
        assert!(report.is_empty());
        assert_eq!(report.projects.len(), 1);
    }

    #[test]
    fn only_the_commit_that_changed_the_eval_set_is_named() {
        let records = [record(
            'a',
            vec![
                stamp(1, verdict(ReviewVerdict::Approve, "r1"), "f1", Some("m1")),
                stamp(5, verdict(ReviewVerdict::Approve, "r2"), "f2", Some("m1")),
            ],
        )];
        let projects = of(&records);
        // f1, republished unchanged, then f2.
        let fingerprints = [
            published("f2", 'c', Some(4)),
            published("f1", 'a', Some(0)),
            published("f1", 'b', Some(2)),
        ];
        let report = report(Inputs {
            fingerprints: &fingerprints,
            ..inputs(&projects)
        });
        let named: Vec<Vec<CommitSha>> = report.projects[0]
            .windows
            .iter()
            .map(|w| w.changed_by.iter().map(|(_, c)| c.clone()).collect())
            .collect();
        assert_eq!(
            named,
            vec![
                vec![fingerprints[1].commit.clone()],
                vec![fingerprints[0].commit.clone()]
            ]
        );
    }

    #[test]
    fn a_restored_eval_set_is_a_window_of_its_own_set_by_the_commit_that_restored_it() {
        let records = [record(
            'a',
            vec![
                stamp(1, verdict(ReviewVerdict::Approve, "r1"), "f1", Some("m1")),
                stamp(3, verdict(ReviewVerdict::Approve, "r2"), "f2", Some("m1")),
                stamp(5, verdict(ReviewVerdict::Approve, "r3"), "f1", Some("m1")),
            ],
        )];
        let projects = of(&records);
        // f1, changed to f2, then restored to f1.
        let fingerprints = [
            published("f1", 'a', Some(0)),
            published("f2", 'b', Some(2)),
            published("f1", 'c', Some(4)),
        ];
        let report = report(Inputs {
            fingerprints: &fingerprints,
            ..inputs(&projects)
        });
        let shape: Vec<(Option<&str>, Vec<&CommitSha>)> = report.projects[0]
            .windows
            .iter()
            .map(|w| {
                (
                    w.fingerprint.as_deref(),
                    w.changed_by.iter().map(|(_, c)| c).collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (Some("f1"), vec![&fingerprints[0].commit]),
                (Some("f2"), vec![&fingerprints[1].commit]),
                (Some("f1"), vec![&fingerprints[2].commit]),
            ]
        );
    }

    #[test]
    fn an_untimed_record_of_the_same_eval_set_leaves_its_change_unnamed() {
        let records = [record(
            'a',
            vec![stamp(
                1,
                verdict(ReviewVerdict::Approve, "r1"),
                "f1",
                Some("m1"),
            )],
        )];
        let projects = of(&records);
        // The timed record precedes the stamp, so only the untimed one —
        // which may have come first — keeps it from being named.
        let fingerprints = [published("f1", 'a', None), published("f1", 'b', Some(0))];
        let report = report(Inputs {
            fingerprints: &fingerprints,
            ..inputs(&projects)
        });
        let window = &report.projects[0].windows[0];
        assert_eq!((window.changed_by.len(), window.limitations.len()), (0, 1));
    }

    #[test]
    fn verdicts_of_different_phases_are_different_reviews() {
        let build = stamp(
            2,
            StampFact::BuildVerdict {
                verdict: BuildVerdict::ChangesRequested,
                target: CommitSha::parse(&"d".repeat(40)).unwrap(),
                report: ContentDigest::new("b1"),
            },
            "f1",
            Some("m1"),
        );
        let records = [record(
            'a',
            vec![
                stamp(1, verdict(ReviewVerdict::Approve, "r1"), "f1", Some("m1")),
                build,
            ],
        )];
        let projects = of(&records);
        let tally = &report(inputs(&projects)).projects[0].windows[0].models[0].tally;
        assert_eq!((tally.reviews, tally.rounds, tally.not_approved), (2, 2, 1));
    }

    #[test]
    fn a_record_of_unknown_time_names_no_commit_and_is_a_limitation() {
        let records = [record(
            'a',
            vec![stamp(
                1,
                verdict(ReviewVerdict::Approve, "r1"),
                "f1",
                Some("m1"),
            )],
        )];
        let projects = of(&records);
        let fingerprints = [published("f1", 'a', None)];
        let report = report(Inputs {
            fingerprints: &fingerprints,
            ..inputs(&projects)
        });
        let window = &report.projects[0].windows[0];
        assert!(window.changed_by.is_empty());
        assert_eq!((report.limitations.len(), window.limitations.len()), (1, 1));
    }
}
