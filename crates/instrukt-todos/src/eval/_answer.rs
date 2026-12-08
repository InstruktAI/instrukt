//! What a computer answers to an evaluation request
//! (`project/instrukt/spec/feature/work/eval-report`, "Computers in a
//! report", and `project/instrukt/spec/feature/work/eval-query`, "Computers
//! and companies"): per operator project, its outcomes and aggregate behavior
//! counts per eval set and model across stamps and operator-project activity,
//! with only the earliest and latest stamp or activity time of each row, the
//! commits it records setting each set, optional aggregate lens counts, and
//! the limitations it found. No stamp, artifact, conversation, individual
//! governed or runtime activity entry, session list, workspace list, or
//! company evidence leaves the computer.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::interfaces::EvaluationAnswers;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::_query::{
    LocalBehaviorSlice, SessionMeta, compute_local_behavior, governed_row_model, index_sessions,
};
use super::_query_types::{
    ActivityActionCount, ActivityScopeGroup, BehaviorCounts, DocReadCount, HomeEvalScope, Lens,
    QueryFilter, QueryScope, RefusalGroupRow,
};
use super::_read::{Limitation, Reading, read};
use super::{ChangePoints, Model, Tally, change_points, model_of, tally};
use crate::activity::{ActionOutcome, ActivitySnapshot, GovernedAction, OutcomeCode};
use crate::evidence::StampRecord;
use crate::work::{Clock, TodoRecord, Work};

/// The one request and answer format this build knows.
pub const ANSWER_FORMAT: u32 = 1;

/// An evaluation request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub format: u32,
    /// The start of the requested range.
    pub since: Option<Timestamp>,
    /// Optional lens for `eval query` fleet requests; omitted by `eval report`
    /// and older peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens: Option<Lens>,
    /// Optional doctrine window filter (eval fingerprint).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    /// Optional operator project filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectSlug>,
    /// Optional model filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Aggregate snippet read counts for one doctrine window on an answering computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetDocWindowCounts {
    pub fingerprint: Option<String>,
    pub reads: Vec<DocReadCount>,
}

/// Aggregate-only lens counts carried on `Answer` for `eval query` fleet requests.
/// Never carries individual entries, session lists, workspace lists, or company rows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetLensCounts {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activity: Vec<ActivityScopeGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doc_reads: Vec<FleetDocWindowCounts>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refusals: Vec<RefusalGroupRow>,
}

/// A computer's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub format: u32,
    /// What limits this computer's whole answer.
    pub limitations: Vec<String>,
    /// Every operator project this computer knows, in its reading order.
    pub projects: Vec<ProjectAnswer>,
    /// Optional aggregate lens counts for `eval query` requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens_counts: Option<FleetLensCounts>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectAnswer {
    pub project: ProjectSlug,
    pub limitations: Vec<String>,
    pub sets: Vec<SetAnswer>,
}

/// One eval set's outcomes and behavior counts in a project, across stamps and
/// operator-project activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAnswer {
    /// `None` for evidence that copied no eval fingerprint.
    pub fingerprint: Option<String>,
    /// Every timed change point this computer records for the set.
    pub changed_by: Vec<(ProjectSlug, CommitSha)>,
    /// Whether this computer recorded the set with a commit of unknown
    /// time, so it cannot say which commit set it.
    pub order_unknown: bool,
    pub models: Vec<ModelAnswer>,
}

/// One model's outcomes and behavior counts within a set, with its earliest
/// and latest stamp or activity time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelAnswer {
    pub model: Model,
    pub first: Timestamp,
    pub last: Timestamp,
    pub tally: Tally,
    /// Aggregate behavior counts; `None` on older peers or when this computer's
    /// activity store was unreadable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behavior: Option<BehaviorCounts>,
}

/// Which wording an answer's limitations take: local for this computer's
/// own report, public for an answer that leaves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wording {
    Local,
    Public,
}

/// What a computer answers to the request `request` as it arrived, from
/// what it read: a request of a format this computer does not know is
/// answered in the known format with that limitation.
pub fn answer(request: &Value, reading: &Reading, wording: Wording) -> Answer {
    match serde_json::from_value::<Request>(request.clone()) {
        Ok(request) if request.format == ANSWER_FORMAT => answer_known(&request, reading, wording),
        _ => Answer {
            format: ANSWER_FORMAT,
            limitations: vec![Words { wording }.computer(&Limitation::UnknownRequestFormat)],
            projects: Vec::new(),
            lens_counts: None,
        },
    }
}

/// What a computer answers to `request`, of the known format, from what it
/// read. Company-scoped and global activity never enters `Answer`.
pub fn answer_known(request: &Request, reading: &Reading, wording: Wording) -> Answer {
    let mut words = Words { wording };
    let mut limitations = Vec::new();
    if let Err(error) = &reading.published {
        limitations.push(words.computer(&Limitation::PublicationUnreadable {
            error: error.to_string(),
        }));
    }
    let changes = match &reading.fingerprints {
        Ok(fingerprints) => change_points(fingerprints),
        Err(error) => {
            limitations.push(words.computer(&Limitation::FingerprintsUnreadable {
                error: error.to_string(),
            }));
            change_points(&[])
        }
    };
    if changes.untimed > 0 {
        limitations.push(words.computer(&Limitation::UntimedFingerprints {
            count: changes.untimed,
        }));
    }

    let filter = QueryFilter {
        since: request.since,
        window: request.window.clone(),
        project: request.project.clone(),
        company: None,
        model: request.model.clone(),
        computers: Vec::new(),
        home_scope: HomeEvalScope::Operator,
    };

    let (activity_readable, sessions, behavior_by_project) = match &reading.activity {
        Ok(snap) => {
            let sessions = index_sessions(snap);
            let slices = compute_local_behavior(
                snap,
                &sessions,
                reading.runtime_activity_supported,
                request.since,
                Some(&filter),
            );
            let mut by_project: BTreeMap<
                ProjectSlug,
                BTreeMap<Option<String>, BTreeMap<Model, LocalBehaviorSlice>>,
            > = BTreeMap::new();
            for ((scope, fp, model), slice) in slices {
                // Strictly operator projects only — company and global evidence
                // never leave the computer.
                if let QueryScope::Project(slug) = scope {
                    by_project
                        .entry(slug)
                        .or_default()
                        .entry(fp)
                        .or_default()
                        .insert(model, slice);
                }
            }
            (true, Some(sessions), by_project)
        }
        Err(error) => {
            limitations.push(words.computer(&Limitation::ActivityUnreadable {
                error: error.clone(),
            }));
            (false, None, BTreeMap::new())
        }
    };

    // Union operator projects from `reading.projects` (preserving reading order)
    // and activity-only operator projects (sorted by slug).
    let mut seen_projects: BTreeSet<ProjectSlug> = BTreeSet::new();
    let mut projects = Vec::new();
    for read in &reading.projects {
        if request
            .project
            .as_ref()
            .is_some_and(|wanted| wanted != &read.project)
        {
            continue;
        }
        seen_projects.insert(read.project.clone());
        let mut stamp_sets: BTreeMap<Option<String>, Vec<(&TodoRecord, &StampRecord)>> =
            BTreeMap::new();
        for record in &read.records {
            for stamp in &record.stamps {
                if request.since.is_some_and(|since| stamp.at < since) {
                    continue;
                }
                if !filter.allows_window(stamp.eval_fingerprint.as_deref()) {
                    continue;
                }
                if !filter.allows_model(&model_of(stamp)) {
                    continue;
                }
                stamp_sets
                    .entry(stamp.eval_fingerprint.clone())
                    .or_default()
                    .push((record, stamp));
            }
        }
        let proj_behavior = behavior_by_project.get(&read.project);
        let sets = project_sets(
            &stamp_sets,
            proj_behavior,
            &changes,
            activity_readable,
            reading.runtime_activity_supported,
        );
        projects.push(ProjectAnswer {
            project: read.project.clone(),
            limitations: read
                .limitations
                .iter()
                .map(|limitation| words.project(&read.project, limitation))
                .collect(),
            sets,
        });
    }

    let empty_stamps: BTreeMap<Option<String>, Vec<(&TodoRecord, &StampRecord)>> = BTreeMap::new();
    for (slug, proj_behavior) in &behavior_by_project {
        if seen_projects.contains(slug) {
            continue;
        }
        if request
            .project
            .as_ref()
            .is_some_and(|wanted| wanted != slug)
        {
            continue;
        }
        let sets = project_sets(
            &empty_stamps,
            Some(proj_behavior),
            &changes,
            activity_readable,
            reading.runtime_activity_supported,
        );
        projects.push(ProjectAnswer {
            project: slug.clone(),
            limitations: Vec::new(),
            sets,
        });
    }

    let lens_counts = match (request.lens, &reading.activity, sessions.as_ref()) {
        (Some(lens), Ok(snap), Some(sessions)) => {
            build_fleet_lens_counts(lens, snap, sessions, &filter)
        }
        _ => None,
    };

    let has_evidence = projects.iter().any(|p| !p.sets.is_empty());
    if !reading.runtime_activity_supported
        && (has_evidence || matches!(request.lens, Some(Lens::Summary | Lens::Bypasses)))
    {
        limitations.push(words.computer(&Limitation::RuntimeActivityUnavailable));
    }

    Answer {
        format: ANSWER_FORMAT,
        limitations,
        projects,
        lens_counts,
    }
}

fn project_sets(
    stamp_sets: &BTreeMap<Option<String>, Vec<(&TodoRecord, &StampRecord)>>,
    proj_behavior: Option<&BTreeMap<Option<String>, BTreeMap<Model, LocalBehaviorSlice>>>,
    changes: &ChangePoints,
    activity_readable: bool,
    runtime_supported: bool,
) -> Vec<SetAnswer> {
    let mut fingerprints: BTreeSet<Option<String>> = BTreeSet::new();
    fingerprints.extend(stamp_sets.keys().cloned());
    if let Some(beh) = proj_behavior {
        fingerprints.extend(beh.keys().cloned());
    }
    fingerprints
        .into_iter()
        .filter_map(|fp| {
            let stamps = stamp_sets.get(&fp).map(Vec::as_slice).unwrap_or(&[]);
            let behavior = proj_behavior.and_then(|m| m.get(&fp));
            set(
                fp.as_deref(),
                stamps,
                behavior,
                changes,
                activity_readable,
                runtime_supported,
            )
        })
        .collect()
}

/// One eval set's answer from all of its stamps and operator-project behavior
/// slices in a project.
fn set(
    fingerprint: Option<&str>,
    stamps: &[(&TodoRecord, &StampRecord)],
    behavior_slices: Option<&BTreeMap<Model, LocalBehaviorSlice>>,
    changes: &ChangePoints,
    activity_readable: bool,
    runtime_supported: bool,
) -> Option<SetAnswer> {
    let mut stamps_by_model: BTreeMap<Model, Vec<(&TodoRecord, &StampRecord)>> = BTreeMap::new();
    for (record, stamp) in stamps {
        stamps_by_model
            .entry(model_of(stamp))
            .or_default()
            .push((record, stamp));
    }

    let mut all_models: BTreeSet<Model> = BTreeSet::new();
    all_models.extend(stamps_by_model.keys().cloned());
    if let Some(slices) = behavior_slices {
        all_models.extend(slices.keys().cloned());
    }

    let models: Vec<ModelAnswer> = all_models
        .into_iter()
        .filter_map(|model| {
            let model_stamps = stamps_by_model.get(&model);
            let slice = behavior_slices.and_then(|m| m.get(&model));
            let mut first: Option<Timestamp> = None;
            let mut last: Option<Timestamp> = None;
            let row_tally = if let Some(list) = model_stamps {
                for (_, s) in list {
                    first = Some(first.map_or(s.at, |cur| cur.min(s.at)));
                    last = Some(last.map_or(s.at, |cur| cur.max(s.at)));
                }
                tally(list)
            } else {
                Tally::default()
            };
            let behavior = if activity_readable {
                if let Some(s) = slice {
                    if let Some(f) = s.first {
                        first = Some(first.map_or(f, |cur| cur.min(f)));
                    }
                    if let Some(l) = s.last {
                        last = Some(last.map_or(l, |cur| cur.max(l)));
                    }
                    Some(s.counts.clone())
                } else {
                    Some(BehaviorCounts {
                        runtime_sessions: runtime_supported.then_some(0),
                        ungoverned_first_sessions: runtime_supported.then_some(0),
                        ..BehaviorCounts::default()
                    })
                }
            } else {
                None
            };
            let (first, last) = (first?, last?);
            Some(ModelAnswer {
                model,
                first,
                last,
                tally: row_tally,
                behavior,
            })
        })
        .collect();

    if models.is_empty() {
        return None;
    }

    Some(SetAnswer {
        fingerprint: fingerprint.map(str::to_owned),
        changed_by: fingerprint
            .and_then(|f| changes.by_fingerprint.get(f))
            .map(|points| {
                points
                    .iter()
                    .map(|(_, project, commit)| (project.clone(), commit.clone()))
                    .collect()
            })
            .unwrap_or_default(),
        order_unknown: fingerprint.is_some_and(|f| changes.untimed_fingerprints.contains(f)),
        models,
    })
}

/// Computes aggregate-only lens counts strictly from operator-project entries.
/// Company-scoped and global entries are excluded so they never leave the computer.
fn build_fleet_lens_counts(
    lens: Lens,
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    filter: &QueryFilter,
) -> Option<FleetLensCounts> {
    match lens {
        Lens::Activity => {
            let mut grouped: BTreeMap<QueryScope, BTreeMap<GovernedAction, (usize, usize, usize)>> =
                BTreeMap::new();
            for row in &snap.governed_actions {
                if filter.since.is_some_and(|s| row.occurred_at < s) {
                    continue;
                }
                let scope = QueryScope::from_entry(&row.scope);
                if !matches!(scope, QueryScope::Project(_)) {
                    continue;
                }
                let model = governed_row_model(row, sessions);
                if !filter.allows_scope(&scope)
                    || !filter.allows_window(row.eval_fingerprint.as_deref())
                    || !filter.allows_model(&model)
                {
                    continue;
                }
                let counts = grouped
                    .entry(scope)
                    .or_default()
                    .entry(row.action)
                    .or_default();
                match row.outcome {
                    ActionOutcome::Completed => counts.0 += 1,
                    ActionOutcome::Refused => counts.1 += 1,
                    ActionOutcome::Failed => counts.2 += 1,
                }
            }
            let activity = grouped
                .into_iter()
                .map(|(scope, actions)| ActivityScopeGroup {
                    scope,
                    counts: actions
                        .into_iter()
                        .map(
                            |(action, (completed, refused, failed))| ActivityActionCount {
                                action,
                                completed,
                                refused,
                                failed,
                                total: completed + refused + failed,
                            },
                        )
                        .collect(),
                })
                .collect();
            Some(FleetLensCounts {
                activity,
                ..FleetLensCounts::default()
            })
        }
        Lens::Docs => {
            let mut reads_by_window: BTreeMap<Option<String>, BTreeMap<String, usize>> =
                BTreeMap::new();
            for row in &snap.governed_actions {
                if row.action != GovernedAction::DocsGet || row.outcome != ActionOutcome::Completed
                {
                    continue;
                }
                if filter.since.is_some_and(|s| row.occurred_at < s) {
                    continue;
                }
                let scope = QueryScope::from_entry(&row.scope);
                if !matches!(scope, QueryScope::Project(_)) {
                    continue;
                }
                let model = governed_row_model(row, sessions);
                if !filter.allows_scope(&scope)
                    || !filter.allows_window(row.eval_fingerprint.as_deref())
                    || !filter.allows_model(&model)
                {
                    continue;
                }
                let Some(subject) = row.subject.as_deref() else {
                    continue;
                };
                let window_entry = reads_by_window
                    .entry(row.eval_fingerprint.clone())
                    .or_default();
                for part in subject.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    *window_entry.entry(part.to_owned()).or_insert(0) += 1;
                }
            }
            let doc_reads = reads_by_window
                .into_iter()
                .map(|(fingerprint, counts)| {
                    let mut reads: Vec<DocReadCount> = counts
                        .into_iter()
                        .map(|(snippet, reads)| DocReadCount { snippet, reads })
                        .collect();
                    reads.sort_by(|a, b| {
                        b.reads
                            .cmp(&a.reads)
                            .then_with(|| a.snippet.cmp(&b.snippet))
                    });
                    FleetDocWindowCounts { fingerprint, reads }
                })
                .collect();
            Some(FleetLensCounts {
                doc_reads,
                ..FleetLensCounts::default()
            })
        }
        Lens::Refusals => {
            #[derive(PartialEq, Eq, PartialOrd, Ord)]
            struct RefusalKey {
                scope: QueryScope,
                action: GovernedAction,
                role: Option<String>,
                eval_fingerprint: Option<String>,
                outcome: ActionOutcome,
                code: Option<OutcomeCode>,
            }
            let mut counts: BTreeMap<RefusalKey, usize> = BTreeMap::new();
            for row in &snap.governed_actions {
                if !matches!(row.outcome, ActionOutcome::Refused | ActionOutcome::Failed) {
                    continue;
                }
                if filter.since.is_some_and(|s| row.occurred_at < s) {
                    continue;
                }
                let scope = QueryScope::from_entry(&row.scope);
                if !matches!(scope, QueryScope::Project(_)) {
                    continue;
                }
                let model = governed_row_model(row, sessions);
                if !filter.allows_scope(&scope)
                    || !filter.allows_window(row.eval_fingerprint.as_deref())
                    || !filter.allows_model(&model)
                {
                    continue;
                }
                let role = row.role.clone().or_else(|| {
                    row.session_id
                        .as_deref()
                        .and_then(|sid| sessions.get(sid))
                        .and_then(|meta| meta.role.clone())
                });
                *counts
                    .entry(RefusalKey {
                        scope,
                        action: row.action,
                        role,
                        eval_fingerprint: row.eval_fingerprint.clone(),
                        outcome: row.outcome,
                        code: row.code,
                    })
                    .or_insert(0) += 1;
            }
            let refusals = counts
                .into_iter()
                .map(|(key, count)| RefusalGroupRow {
                    scope: key.scope,
                    action: key.action,
                    role: key.role,
                    eval_fingerprint: key.eval_fingerprint,
                    outcome: key.outcome,
                    code: key.code,
                    count,
                })
                .collect();
            Some(FleetLensCounts {
                refusals,
                ..FleetLensCounts::default()
            })
        }
        Lens::Summary | Lens::Bypasses | Lens::Workspaces => None,
    }
}

/// Words limitations; an answer leaving this computer logs the detail of
/// each where its public wording points.
struct Words {
    wording: Wording,
}

impl Words {
    fn computer(&mut self, limitation: &Limitation) -> String {
        match self.wording {
            Wording::Local => limitation.local(),
            Wording::Public => {
                tracing::warn!(
                    event = "eval_answer_limited",
                    cause = limitation.cause(),
                    scope = "computer",
                    detail = %limitation.log_detail()
                );
                limitation.public()
            }
        }
    }

    fn project(&mut self, project: &ProjectSlug, limitation: &Limitation) -> String {
        match self.wording {
            Wording::Local => limitation.local(),
            Wording::Public => {
                tracing::warn!(
                    event = "eval_answer_limited",
                    cause = limitation.cause(),
                    scope = "project",
                    project = %project,
                    detail = %limitation.log_detail()
                );
                limitation.public()
            }
        }
    }
}

/// An answer the requesting computer cannot read.
#[derive(Debug, thiserror::Error)]
pub enum Unreadable {
    #[error("the answer is not of a known form: {0}")]
    Form(String),
    #[error("the answer is of format {0}, which this computer does not know")]
    Format(u64),
    #[error("the answer holds {0} more than once")]
    Duplicate(String),
}

/// Reads an answer as it arrived: one of an unknown format, one that does
/// not decode, or one holding a project, an eval set within a project or a
/// model within a set more than once is unreadable.
pub fn decode(body: &str) -> Result<Answer, Unreadable> {
    let value: Value =
        serde_json::from_str(body).map_err(|error| Unreadable::Form(error.to_string()))?;
    match value.get("format").and_then(Value::as_u64) {
        Some(format) if format == u64::from(ANSWER_FORMAT) => {}
        Some(format) => return Err(Unreadable::Format(format)),
        None => return Err(Unreadable::Form("no format".into())),
    }
    let answer: Answer =
        serde_json::from_value(value).map_err(|error| Unreadable::Form(error.to_string()))?;
    let mut projects = BTreeSet::new();
    for project in &answer.projects {
        if !projects.insert(&project.project) {
            return Err(Unreadable::Duplicate(format!(
                "project {}",
                project.project
            )));
        }
        let mut sets = BTreeSet::new();
        for set in &project.sets {
            if !sets.insert(&set.fingerprint) {
                return Err(Unreadable::Duplicate(format!(
                    "an eval set in project {}",
                    project.project
                )));
            }
            let mut models = BTreeSet::new();
            for model in &set.models {
                if !models.insert(&model.model) {
                    return Err(Unreadable::Duplicate(format!(
                        "a model in an eval set of project {}",
                        project.project
                    )));
                }
            }
        }
    }
    Ok(answer)
}

/// Work's answer to other computers' evaluation requests, hosted by the
/// runner: this home's reading, with no current project, in public
/// wording.
pub struct EvaluationAnswering {
    home: Home,
    env: Env,
    clock: Clock,
    runtimes: instrukt_runtime::RuntimeRegistry,
}

impl EvaluationAnswering {
    pub fn new(
        home: Home,
        env: Env,
        clock: Clock,
        runtimes: instrukt_runtime::RuntimeRegistry,
    ) -> Self {
        Self {
            home,
            env,
            clock,
            runtimes,
        }
    }
}

impl EvaluationAnswers for EvaluationAnswering {
    fn answer(&self, request: Value) -> Result<Value, serde_json::Error> {
        let work = Work::new(
            self.home.clone(),
            self.env.clone(),
            self.clock.clone(),
            self.runtimes.clone(),
        );
        let reading = read(&self.home, &work, None);
        serde_json::to_value(answer(&request, &reading, Wording::Public))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use jiff::Timestamp;
    use serde_json::{Value, json};

    use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef, TodoSlug};
    use instrukt_core::publication::EvalFingerprint;
    use instrukt_runner::interfaces::{CatchUp, TodoKind};

    use super::{ANSWER_FORMAT, Answer, Wording, answer, decode};
    use crate::activity::{
        ActionOutcome, ActivitySnapshot, EntryScope, GovernedAction, GovernedActionRow,
        OutcomeCode, RuntimeActKind, RuntimeActRow, RuntimeActStatus, SessionAttributionRow,
    };
    use crate::eval::_read::{Limitation, ProjectRead, Reading, Stored, Why};
    use crate::eval::{BehaviorCounts, Model, Tally};
    use crate::evidence::{
        Actor, ContentDigest, ModelIdentity, ModelProvenance, PreparationReview, ReviewVerdict,
        StampFact, StampRecord,
    };
    use crate::work::{TodoId, TodoRecord};

    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_second(1_900_000_000 + seconds).unwrap()
    }

    fn stamp(seconds: i64, report: &str, fingerprint: &str) -> StampRecord {
        StampRecord {
            source_comment_key: None,
            fact: StampFact::PreparationVerdict {
                phase: PreparationReview::PrdReview,
                verdict: ReviewVerdict::NeedsWork,
                target: ContentDigest::new("prd"),
                report: ContentDigest::new(report),
            },
            at: at(seconds),
            actor: Actor::Session(SessionRef::parse("agent-cli:s1").unwrap()),
            model: Some(ModelIdentity {
                model: "m1".into(),
                version: "1".into(),
            }),
            eval_fingerprint: Some(fingerprint.into()),
            role: None,
            human_involved: None,
            sequence: 0,
            model_provenance: ModelProvenance::Reported,
        }
    }

    fn record(fill: char, stamps: Vec<StampRecord>) -> TodoRecord {
        TodoRecord {
            schema: 1,
            id: TodoId::parse(&fill.to_string().repeat(32)).unwrap(),
            project: slug("demo"),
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

    fn slug(name: &str) -> ProjectSlug {
        ProjectSlug::parse(name).unwrap()
    }

    fn reading(projects: Vec<ProjectRead>, fingerprints: Vec<EvalFingerprint>) -> Reading {
        Reading {
            projects,
            published: Ok(()),
            fingerprints: Ok(fingerprints),
            activity: Ok(ActivitySnapshot::default()),
            runtime_activity_supported: true,
        }
    }

    fn project(name: &str, records: Vec<TodoRecord>, limitations: Vec<Limitation>) -> ProjectRead {
        ProjectRead {
            project: slug(name),
            records,
            limitations,
        }
    }

    fn request() -> Value {
        json!({"format": 1, "since": null})
    }

    #[test]
    fn a_restored_eval_set_is_counted_once_across_its_periods() {
        let records = vec![record(
            'a',
            vec![
                stamp(1, "r1", "A"),
                stamp(2, "r2", "B"),
                stamp(3, "r1", "A"),
            ],
        )];
        let answered = answer(
            &request(),
            &reading(vec![project("demo", records, Vec::new())], Vec::new()),
            Wording::Public,
        );
        let a = &answered.projects[0].sets[0];
        assert_eq!(a.fingerprint.as_deref(), Some("A"));
        assert_eq!(
            (a.models[0].first, a.models[0].last),
            (at(1), at(3)),
            "the set spans both periods"
        );
        assert_eq!(
            (
                a.models[0].tally.todos,
                a.models[0].tally.reviews,
                a.models[0].tally.findings,
                a.models[0].tally.rounds
            ),
            (1, 1, 1, 2),
            "one todo, review and findings report, two rounds"
        );
    }

    #[test]
    fn an_answer_holds_only_outcome_numbers() {
        let fingerprints = vec![EvalFingerprint {
            fingerprint: "A".into(),
            snippets: 1,
            prose: None,
            units: None,
            project: slug("flows"),
            commit: CommitSha::parse(&"c".repeat(40)).unwrap(),
            recorded_at: Some(at(0)),
        }];
        let records = vec![record('a', vec![stamp(1, "r1", "A")])];
        let answered = answer(
            &request(),
            &reading(vec![project("demo", records, Vec::new())], fingerprints),
            Wording::Public,
        );
        let wire = serde_json::to_value(&answered).unwrap();
        let keys = |value: &Value| -> BTreeSet<String> {
            value.as_object().unwrap().keys().cloned().collect()
        };
        let named = |names: &[&str]| -> BTreeSet<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        };
        let project = &wire["projects"][0];
        let set = &project["sets"][0];
        let row = &set["models"][0];
        for (value, fields) in [
            (&wire, named(&["format", "limitations", "projects"])),
            (project, named(&["project", "limitations", "sets"])),
            (
                set,
                named(&["fingerprint", "changed_by", "order_unknown", "models"]),
            ),
            (row, named(&["model", "first", "last", "tally", "behavior"])),
            (&row["model"], named(&["kind", "model", "version"])),
            (
                &row["tally"],
                named(&[
                    "todos",
                    "stamps",
                    "approved",
                    "not_approved",
                    "reviews",
                    "rounds",
                    "findings",
                    "returns",
                    "human",
                ]),
            ),
            (
                &row["behavior"],
                named(&[
                    "governed_actions",
                    "refused_actions",
                    "failed_actions",
                    "runtime_sessions",
                    "ungoverned_first_sessions",
                ]),
            ),
        ] {
            assert_eq!(keys(value), fields);
        }
    }

    #[test]
    fn a_missing_checkout_is_a_public_limitation_in_an_answer_and_local_in_a_report() {
        let missing = |path: &str| Limitation::Project {
            why: Why::CheckoutMissing {
                checkout: path.into(),
            },
            stored: Stored::Shown,
        };
        let read = |path: &str| {
            reading(
                vec![project("demo", Vec::new(), vec![missing(path)])],
                Vec::new(),
            )
        };
        let one = "/sentinel/checkout/one";
        let public = answer(&request(), &read(one), Wording::Public);
        assert_eq!(public.projects[0].limitations, vec![missing(one).public()]);
        let elsewhere = answer(&request(), &read("/sentinel/checkout/two"), Wording::Public);
        assert_eq!(
            serde_json::to_value(&public).unwrap(),
            serde_json::to_value(&elsewhere).unwrap(),
            "the answer carries nothing of the checkout's path"
        );
        let local = answer(&request(), &read(one), Wording::Local);
        assert_eq!(local.projects[0].limitations, vec![missing(one).local()]);
    }

    #[test]
    fn a_known_project_with_no_stamps_in_range_is_answered_with_no_sets() {
        let records = vec![record('a', vec![stamp(1, "r1", "A")])];
        let answered = answer(
            &json!({"format": 1, "since": at(10)}),
            &reading(
                vec![
                    project("demo", records, Vec::new()),
                    project("other", Vec::new(), Vec::new()),
                ],
                Vec::new(),
            ),
            Wording::Public,
        );
        let shape: Vec<(&str, usize)> = answered
            .projects
            .iter()
            .map(|p| (p.project.as_str(), p.sets.len()))
            .collect();
        assert_eq!(shape, vec![("demo", 0), ("other", 0)]);
    }

    #[test]
    fn an_unknown_request_format_is_answered_in_the_known_format_with_its_limitation() {
        let answered = answer(
            &json!({"format": 2}),
            &reading(Vec::new(), Vec::new()),
            Wording::Public,
        );
        assert_eq!(
            answered,
            Answer {
                format: ANSWER_FORMAT,
                limitations: vec![Limitation::UnknownRequestFormat.public()],
                projects: Vec::new(),
                lens_counts: None,
            }
        );
    }

    #[test]
    fn decode_refuses_duplicates_and_unknown_formats() {
        let set = json!({"fingerprint": "A", "changed_by": [], "order_unknown": false, "models": [
            {"model": {"kind": "human"}, "first": at(1), "last": at(1), "tally": Tally::default()}
        ]});
        let body = |projects: Value| {
            json!({"format": 1, "limitations": [], "projects": projects}).to_string()
        };
        let project = |sets: Value| json!({"project": "demo", "limitations": [], "sets": sets});
        assert!(decode(&body(json!([project(json!([set.clone()]))]))).is_ok());
        let mut doubled_model = set.clone();
        doubled_model["models"] = json!([set["models"][0].clone(), set["models"][0].clone()]);
        for refused in [
            body(json!([project(json!([])), project(json!([]))])),
            body(json!([project(json!([set.clone(), set.clone()]))])),
            body(json!([project(json!([doubled_model]))])),
            json!({"format": 2, "limitations": [], "projects": []}).to_string(),
            "not json".to_owned(),
        ] {
            assert!(decode(&refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn decode_tolerates_older_v1_answers_and_unknown_extra_fields() {
        let older = json!({
            "format": 1,
            "limitations": [],
            "projects": [{
                "project": "demo",
                "limitations": [],
                "sets": [{
                    "fingerprint": "A",
                    "changed_by": [],
                    "order_unknown": false,
                    "models": [{
                        "model": {"kind": "human"},
                        "first": at(1),
                        "last": at(2),
                        "tally": Tally::default()
                    }]
                }]
            }]
        })
        .to_string();
        let decoded = decode(&older).expect("older v1 payload decodes");
        assert_eq!(decoded.lens_counts, None);
        assert_eq!(decoded.projects[0].sets[0].models[0].behavior, None);

        let newer = json!({
            "format": 1,
            "limitations": [],
            "future_top_field": "ignored",
            "projects": [{
                "project": "demo",
                "limitations": [],
                "future_project_field": 42,
                "sets": [{
                    "fingerprint": "A",
                    "changed_by": [],
                    "order_unknown": false,
                    "models": [{
                        "model": {"kind": "human"},
                        "first": at(1),
                        "last": at(2),
                        "tally": Tally::default(),
                        "future_model_field": true
                    }]
                }]
            }]
        })
        .to_string();
        let decoded_newer = decode(&newer).expect("newer v1 payload with extra fields decodes");
        assert_eq!(decoded_newer.projects.len(), 1);
    }

    #[test]
    fn company_evidence_and_individual_entries_never_leave_the_computer() {
        let snap = ActivitySnapshot {
            session_attributions: vec![SessionAttributionRow {
                session_id: "t3:secret-session".into(),
                attributed_at: at(5),
                role: "company-agent".into(),
                provider: Some("anthropic".into()),
                model: Some("claude-sonnet".into()),
                model_version: None,
                scope: EntryScope::Company(slug("acme")),
                eval_fingerprint: Some("fp-acme".into()),
            }],
            governed_actions: vec![
                GovernedActionRow {
                    machine_id: "aaaaaaaaaaaaaaaa".into(),
                    occurred_at: at(10),
                    session_id: Some("t3:secret-session".into()),
                    role: Some("company-agent".into()),
                    human_involved: None,
                    scope: EntryScope::Company(slug("acme")),
                    eval_fingerprint: Some("fp-acme".into()),
                    action: GovernedAction::DocsGet,
                    subject: Some("company/secret/doc".into()),
                    outcome: ActionOutcome::Completed,
                    code: None,
                    result_ref: None,
                },
                GovernedActionRow {
                    machine_id: "aaaaaaaaaaaaaaaa".into(),
                    occurred_at: at(12),
                    session_id: Some("t3:proj-session".into()),
                    role: Some("builder".into()),
                    human_involved: None,
                    scope: EntryScope::Project(slug("demo")),
                    eval_fingerprint: Some("fp-demo".into()),
                    action: GovernedAction::DocsGet,
                    subject: Some("sdlc/policy/testing".into()),
                    outcome: ActionOutcome::Completed,
                    code: None,
                    result_ref: Some("ref-secret-123".into()),
                },
            ],
            captured_sessions: Vec::new(),
            runtime_acts: Vec::new(),
        };
        let rd = Reading {
            projects: vec![project("demo", Vec::new(), Vec::new())],
            published: Ok(()),
            fingerprints: Ok(Vec::new()),
            activity: Ok(snap),
            runtime_activity_supported: true,
        };
        let answered = answer(
            &json!({"format": 1, "since": null, "lens": "activity"}),
            &rd,
            Wording::Public,
        );
        let serialized = serde_json::to_string(&answered).unwrap();
        assert!(
            !serialized.contains("acme"),
            "company slug leaked: {serialized}"
        );
        assert!(
            !serialized.contains("t3:secret-session"),
            "company session leaked: {serialized}"
        );
        assert!(
            !serialized.contains("t3:proj-session"),
            "project session id leaked: {serialized}"
        );
        assert!(
            !serialized.contains("ref-secret-123"),
            "individual entry result_ref leaked: {serialized}"
        );
        let lens_counts = answered.lens_counts.as_ref().expect("activity lens counts");
        assert_eq!(lens_counts.activity.len(), 1);
        assert_eq!(lens_counts.activity[0].counts[0].total, 1);
    }

    #[test]
    fn activity_only_eval_set_emits_set_answer_with_activity_timestamps() {
        let snap = ActivitySnapshot {
            session_attributions: vec![SessionAttributionRow {
                session_id: "t3:s-act".into(),
                attributed_at: at(5),
                role: "builder".into(),
                provider: Some("anthropic".into()),
                model: Some("claude-sonnet".into()),
                model_version: None,
                scope: EntryScope::Project(slug("non-todo-proj")),
                eval_fingerprint: Some("fp-act-only".into()),
            }],
            governed_actions: vec![
                GovernedActionRow {
                    machine_id: "aaaaaaaaaaaaaaaa".into(),
                    occurred_at: at(10),
                    session_id: Some("t3:s-act".into()),
                    role: Some("builder".into()),
                    human_involved: None,
                    scope: EntryScope::Project(slug("non-todo-proj")),
                    eval_fingerprint: Some("fp-act-only".into()),
                    action: GovernedAction::DocsGet,
                    subject: Some("general/principle/grounding".into()),
                    outcome: ActionOutcome::Completed,
                    code: None,
                    result_ref: None,
                },
                GovernedActionRow {
                    machine_id: "aaaaaaaaaaaaaaaa".into(),
                    occurred_at: at(25),
                    session_id: Some("t3:s-act".into()),
                    role: Some("builder".into()),
                    human_involved: None,
                    scope: EntryScope::Project(slug("non-todo-proj")),
                    eval_fingerprint: Some("fp-act-only".into()),
                    action: GovernedAction::RepoCommit,
                    subject: None,
                    outcome: ActionOutcome::Refused,
                    code: Some(OutcomeCode::RoleScopeRefused),
                    result_ref: None,
                },
            ],
            captured_sessions: Vec::new(),
            runtime_acts: vec![RuntimeActRow {
                session_id: "t3:s-act".into(),
                native_item_id: "a1".into(),
                occurred_at: at(30),
                kind: RuntimeActKind::CommandExecution,
                target: Some("cargo".into()),
                status: RuntimeActStatus::Completed,
                exit_code: Some(0),
            }],
        };
        let rd = Reading {
            projects: Vec::new(),
            published: Ok(()),
            fingerprints: Ok(Vec::new()),
            activity: Ok(snap),
            runtime_activity_supported: true,
        };
        let answered = answer(&request(), &rd, Wording::Public);
        assert_eq!(answered.projects.len(), 1);
        assert_eq!(answered.projects[0].project.as_str(), "non-todo-proj");
        assert_eq!(answered.projects[0].sets.len(), 1);
        let set = &answered.projects[0].sets[0];
        assert_eq!(set.fingerprint.as_deref(), Some("fp-act-only"));
        assert_eq!(set.models.len(), 1);
        let m = &set.models[0];
        assert_eq!(
            m.model,
            Model::Reported {
                model: "anthropic".into(),
                version: "claude-sonnet".into(),
            }
        );
        assert_eq!((m.first, m.last), (at(10), at(30)));
        assert_eq!(m.tally, Tally::default());
        assert_eq!(
            m.behavior,
            Some(BehaviorCounts {
                governed_actions: 2,
                refused_actions: 1,
                failed_actions: 0,
                runtime_sessions: Some(1),
                ungoverned_first_sessions: Some(0),
            })
        );
    }
}
