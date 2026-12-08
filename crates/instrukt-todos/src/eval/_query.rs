//! Six-lens read-only evaluation query engine (`instrukt eval query <lens>`)
//! (`project/instrukt/spec/feature/work/eval-query`).
//!
//! Joins lock-free snapshots of `state/activity.db`, the work record,
//! `EvalFingerprint`, `GlobalIndex`, and `Workspaces::list` without encoding
//! any doctrine rules or thresholds (`general/principle/intelligence-boundaries`).

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::{Home, Opening};
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runtime::{Capability, RuntimeRegistry};
use jiff::Timestamp;

use super::_query_lenses::{
    build_activity, build_bypasses, build_docs, build_refusals, build_workspaces,
};
pub use super::_query_types::*;
use super::_read::read;
use super::{ChangePoints, Model, Tally, change_points, model_of, tally};
use crate::activity::{ActionOutcome, ActivitySnapshot, ActivityStore, GovernedActionRow};
use crate::evidence::StampRecord;
use crate::work::{TodoRecord, Work};

/// and `captured_sessions` (fallback).
#[derive(Debug, Clone)]
pub(crate) struct SessionMeta {
    pub role: Option<String>,
    pub model: Model,
    pub scope: QueryScope,
    pub eval_fingerprint: Option<String>,
}

/// Builds a map of `session_id -> SessionMeta` without live runtime I/O.
pub(crate) fn index_sessions(snap: &ActivitySnapshot) -> BTreeMap<String, SessionMeta> {
    let mut map: BTreeMap<String, SessionMeta> = BTreeMap::new();
    for cap in &snap.captured_sessions {
        let model = resolve_model(
            cap.provider.as_deref(),
            cap.model.as_deref(),
            cap.model_version.as_deref(),
        );
        map.insert(
            cap.session_id.clone(),
            SessionMeta {
                role: None,
                model,
                scope: QueryScope::from_entry(&cap.scope),
                eval_fingerprint: None,
            },
        );
    }
    for attr in &snap.session_attributions {
        let attr_model = resolve_model(
            attr.provider.as_deref(),
            attr.model.as_deref(),
            attr.model_version.as_deref(),
        );
        let entry = map
            .entry(attr.session_id.clone())
            .or_insert_with(|| SessionMeta {
                role: Some(attr.role.clone()),
                model: attr_model.clone(),
                scope: QueryScope::from_entry(&attr.scope),
                eval_fingerprint: attr.eval_fingerprint.clone(),
            });
        entry.role = Some(attr.role.clone());
        if attr_model != Model::Unknown {
            entry.model = attr_model;
        }
        entry.scope = QueryScope::from_entry(&attr.scope);
        if attr.eval_fingerprint.is_some() {
            entry.eval_fingerprint = attr.eval_fingerprint.clone();
        }
    }
    // Fill missing eval_fingerprint or role from earliest governed action of the session.
    for row in &snap.governed_actions {
        let Some(sid) = &row.session_id else {
            continue;
        };
        let entry = map.entry(sid.clone()).or_insert_with(|| SessionMeta {
            role: row.role.clone(),
            model: Model::Unknown,
            scope: QueryScope::from_entry(&row.scope),
            eval_fingerprint: row.eval_fingerprint.clone(),
        });
        if entry.role.is_none() {
            entry.role = row.role.clone();
        }
        if entry.eval_fingerprint.is_none() {
            entry.eval_fingerprint = row.eval_fingerprint.clone();
        }
    }
    map
}

/// Converts `(provider, model, model_version)` into `eval::Model`, matching
/// stamps' `Model::Reported { model: provider, version: model }` convention.
pub(crate) fn resolve_model(
    provider: Option<&str>,
    model: Option<&str>,
    model_version: Option<&str>,
) -> Model {
    match (provider, model) {
        (Some(p), Some(m)) if !p.is_empty() && !m.is_empty() => Model::Reported {
            model: p.to_owned(),
            version: m.to_owned(),
        },
        (None, Some(m)) if !m.is_empty() => Model::Reported {
            model: m.to_owned(),
            version: model_version
                .filter(|v| !v.is_empty())
                .unwrap_or("unknown")
                .to_owned(),
        },
        _ => Model::Unknown,
    }
}

pub(crate) fn governed_row_model(
    row: &GovernedActionRow,
    sessions: &BTreeMap<String, SessionMeta>,
) -> Model {
    match &row.session_id {
        Some(sid) => sessions
            .get(sid)
            .map(|m| m.model.clone())
            .unwrap_or(Model::Unknown),
        None => {
            if row.human_involved == Some(true) {
                Model::Human
            } else {
                Model::NoSession
            }
        }
    }
}

/// Returns whether this computer's selected runtime advertises
/// `Capability::BehavioralActivity` (or local runtime acts were already captured).
pub(crate) fn runtime_activity_supported(
    home: &Home,
    env: &Env,
    runtimes: &RuntimeRegistry,
    snap: &ActivitySnapshot,
) -> bool {
    if !snap.captured_sessions.is_empty() || !snap.runtime_acts.is_empty() {
        return true;
    }
    let quiet = home.opened(Opening::Quiet);
    let Ok(config) = Configuration::load_global(&quiet) else {
        return false;
    };
    if !config.runner_runtime_configured().unwrap_or(false) {
        return false;
    }
    let Ok(runtime) = config.runner_runtime() else {
        return false;
    };
    runtimes
        .adapter(runtime.name(), env)
        .is_ok_and(|adapter| adapter.supports(Capability::BehavioralActivity))
}

/// Executes one evaluation lens locally on this computer.
pub fn query_local(
    home: &Home,
    env: &Env,
    work: &Work,
    runtimes: &RuntimeRegistry,
    lens: Lens,
    filter: &QueryFilter,
    now: Timestamp,
) -> QueryResult {
    let mut limitations = Vec::new();
    if let Some(since) = filter.since {
        limitations.push(super::outside_range(since));
    }

    let snap = match ActivityStore::read_all(home) {
        Ok(snap) => snap,
        Err(error) => {
            limitations.push(format!("Activity store could not be read: {error}."));
            ActivitySnapshot::default()
        }
    };
    let runtime_supported = runtime_activity_supported(home, env, runtimes, &snap);
    let sessions = index_sessions(&snap);

    let data = match lens {
        Lens::Summary => {
            let data = build_summary(
                home,
                work,
                &snap,
                &sessions,
                runtime_supported,
                filter,
                &mut limitations,
            );
            LensData::Summary(data)
        }
        Lens::Activity => {
            LensData::Activity(build_activity(&snap, &sessions, filter, &mut limitations))
        }
        Lens::Bypasses => LensData::Bypasses(build_bypasses(
            &snap,
            &sessions,
            runtime_supported,
            filter,
            &mut limitations,
        )),
        Lens::Workspaces => LensData::Workspaces(build_workspaces(
            home,
            &snap,
            &sessions,
            runtime_supported,
            filter,
            &mut limitations,
        )),
        Lens::Docs => LensData::Docs(build_docs(home, &snap, &sessions, filter, &mut limitations)),
        Lens::Refusals => {
            LensData::Refusals(build_refusals(&snap, &sessions, filter, &mut limitations))
        }
    };

    dedup_preserve_order(&mut limitations);
    QueryResult {
        lens,
        generated: now,
        since: filter.since,
        limitations,
        data,
    }
}

fn dedup_preserve_order(items: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    items.retain(|item| seen.insert(item.clone()));
}

/// Computes per-(scope, eval_fingerprint, model) behavioral counts and time spans
/// from a local `ActivitySnapshot`. Used by `summary`, fleet answers, and `eval report`.
#[derive(Debug, Default)]
pub(crate) struct LocalBehaviorSlice {
    pub first: Option<Timestamp>,
    pub last: Option<Timestamp>,
    pub counts: BehaviorCounts,
}

/// Indexes the earliest governed action timestamp per session (strictly from
/// `governed_actions`, NEVER from `session_attributions`).
pub(super) fn earliest_governed_by_session(snap: &ActivitySnapshot) -> BTreeMap<&str, Timestamp> {
    let mut earliest_governed: BTreeMap<&str, Timestamp> = BTreeMap::new();
    for row in &snap.governed_actions {
        if let Some(sid) = row.session_id.as_deref() {
            earliest_governed
                .entry(sid)
                .and_modify(|ts| *ts = (*ts).min(row.occurred_at))
                .or_insert(row.occurred_at);
        }
    }
    earliest_governed
}

/// Computes `(first_act, last_act)` per session across runtime acts at or after `since`.
pub(super) fn runtime_session_spans(
    snap: &ActivitySnapshot,
    since: Option<Timestamp>,
) -> BTreeMap<&str, (Timestamp, Timestamp)> {
    let mut spans: BTreeMap<&str, (Timestamp, Timestamp)> = BTreeMap::new();
    for act in &snap.runtime_acts {
        if since.is_some_and(|s| act.occurred_at < s) {
            continue;
        }
        spans
            .entry(act.session_id.as_str())
            .and_modify(|(first, last)| {
                *first = (*first).min(act.occurred_at);
                *last = (*last).max(act.occurred_at);
            })
            .or_insert((act.occurred_at, act.occurred_at));
    }
    spans
}

/// Returns whether a session's earliest runtime act occurred before any governed
/// action of that session (or with no governed action at all).
pub(super) fn is_ungoverned_first(
    earliest_governed: &BTreeMap<&str, Timestamp>,
    session_id: &str,
    first_act: Timestamp,
) -> bool {
    earliest_governed
        .get(session_id)
        .is_none_or(|g_at| *g_at > first_act)
}

/// Resolves `(scope, eval_fingerprint, model)` for a runtime session from `sessions`.
pub(super) fn session_slice_identity(
    sessions: &BTreeMap<String, SessionMeta>,
    session_id: &str,
) -> (QueryScope, Option<String>, Model) {
    match sessions.get(session_id) {
        Some(meta) => (
            meta.scope.clone(),
            meta.eval_fingerprint.clone(),
            meta.model.clone(),
        ),
        None => (QueryScope::Global, None, Model::Unknown),
    }
}

pub(crate) fn compute_local_behavior(
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    runtime_supported: bool,
    since: Option<Timestamp>,
    filter: Option<&QueryFilter>,
) -> BTreeMap<(QueryScope, Option<String>, Model), LocalBehaviorSlice> {
    let mut slices: BTreeMap<(QueryScope, Option<String>, Model), LocalBehaviorSlice> =
        BTreeMap::new();
    let earliest_governed = earliest_governed_by_session(snap);

    for row in &snap.governed_actions {
        if since.is_some_and(|s| row.occurred_at < s) {
            continue;
        }
        let scope = QueryScope::from_entry(&row.scope);
        let model = governed_row_model(row, sessions);
        if let Some(f) = filter
            && (!f.allows_scope(&scope)
                || !f.allows_window(row.eval_fingerprint.as_deref())
                || !f.allows_model(&model))
        {
            continue;
        }
        let slice = slices
            .entry((scope, row.eval_fingerprint.clone(), model))
            .or_default();
        update_span(slice, row.occurred_at);
        slice.counts.governed_actions += 1;
        match row.outcome {
            ActionOutcome::Completed => {}
            ActionOutcome::Refused => slice.counts.refused_actions += 1,
            ActionOutcome::Failed => slice.counts.failed_actions += 1,
        }
        if runtime_supported {
            slice.counts.runtime_sessions.get_or_insert(0);
            slice.counts.ungoverned_first_sessions.get_or_insert(0);
        }
    }

    if runtime_supported {
        for (sid, (first_act, last_act)) in runtime_session_spans(snap, since) {
            let (scope, fp, model) = session_slice_identity(sessions, sid);
            if let Some(f) = filter
                && (!f.allows_scope(&scope)
                    || !f.allows_window(fp.as_deref())
                    || !f.allows_model(&model))
            {
                continue;
            }
            let slice = slices.entry((scope, fp, model)).or_default();
            update_span(slice, first_act);
            update_span(slice, last_act);
            *slice.counts.runtime_sessions.get_or_insert(0) += 1;
            let slot = slice.counts.ungoverned_first_sessions.get_or_insert(0);
            if is_ungoverned_first(&earliest_governed, sid, first_act) {
                *slot += 1;
            }
        }
    }

    slices
}

fn update_span(slice: &mut LocalBehaviorSlice, at: Timestamp) {
    slice.first = Some(slice.first.map_or(at, |cur| cur.min(at)));
    slice.last = Some(slice.last.map_or(at, |cur| cur.max(at)));
}

fn build_summary(
    home: &Home,
    work: &Work,
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    runtime_supported: bool,
    filter: &QueryFilter,
    limitations: &mut Vec<String>,
) -> SummaryData {
    if !runtime_supported {
        limitations.push(
            "Runtime activity is unavailable on this computer's selected runtime; runtime-act measures are omitted."
                .to_owned(),
        );
    }

    let reading = read(home, work, None);
    if let Err(error) = &reading.published {
        limitations.push(
            super::_read::Limitation::PublicationUnreadable {
                error: error.to_string(),
            }
            .local(),
        );
    }
    let changes = match &reading.fingerprints {
        Ok(fps) => change_points(fps),
        Err(error) => {
            limitations.push(format!(
                "Recorded eval fingerprints cannot be read: {error}."
            ));
            change_points(&[])
        }
    };
    if changes.untimed > 0 {
        limitations.push(super::_read::untimed(changes.untimed));
    }

    type SliceKey = (QueryScope, Option<String>, Model);
    type StampEntries<'a> = Vec<(&'a TodoRecord, &'a StampRecord)>;
    // Gather delivery stamps per (QueryScope, Option<String>, Model).
    let mut stamps_map: BTreeMap<SliceKey, StampEntries<'_>> = BTreeMap::new();
    for proj in &reading.projects {
        let scope = QueryScope::Project(proj.project.clone());
        if !filter.allows_scope(&scope) {
            continue;
        }
        for lim in &proj.limitations {
            limitations.push(format!("Project {}: {}", proj.project, lim.local()));
        }
        for record in &proj.records {
            for stamp in &record.stamps {
                if filter.since.is_some_and(|s| stamp.at < s) {
                    continue;
                }
                if !filter.allows_window(stamp.eval_fingerprint.as_deref()) {
                    continue;
                }
                let model = model_of(stamp);
                if !filter.allows_model(&model) {
                    continue;
                }
                stamps_map
                    .entry((scope.clone(), stamp.eval_fingerprint.clone(), model))
                    .or_default()
                    .push((record, stamp));
            }
        }
    }

    let behavior_map = compute_local_behavior(
        snap,
        sessions,
        runtime_supported,
        filter.since,
        Some(filter),
    );

    // Union all keys across stamps and behavior slices.
    let mut keys: BTreeSet<(QueryScope, Option<String>, Model)> = BTreeSet::new();
    keys.extend(stamps_map.keys().cloned());
    keys.extend(behavior_map.keys().cloned());

    let mut by_scope: BTreeMap<QueryScope, BTreeMap<Option<String>, Vec<Model>>> = BTreeMap::new();
    for (scope, fp, model) in &keys {
        by_scope
            .entry(scope.clone())
            .or_default()
            .entry(fp.clone())
            .or_default()
            .push(model.clone());
    }

    let mut any_unknown_model = false;
    let mut any_unfingerprinted = false;
    let mut scope_groups = Vec::new();

    for (scope, windows_map) in by_scope {
        let mut windows = Vec::new();
        for (fp, models) in windows_map {
            if fp.is_none() {
                any_unfingerprinted = true;
            }
            let mut first: Option<Timestamp> = None;
            let mut last: Option<Timestamp> = None;
            let mut rows = Vec::new();

            for model in models {
                if model == Model::Unknown {
                    any_unknown_model = true;
                }
                let key = (scope.clone(), fp.clone(), model.clone());
                let delivery = if let Some(stamps) = stamps_map.get(&key) {
                    for (_, s) in stamps {
                        first = Some(first.map_or(s.at, |cur| cur.min(s.at)));
                        last = Some(last.map_or(s.at, |cur| cur.max(s.at)));
                    }
                    tally(stamps)
                } else {
                    Tally::default()
                };
                let behavior = if let Some(slice) = behavior_map.get(&key) {
                    if let Some(f) = slice.first {
                        first = Some(first.map_or(f, |cur| cur.min(f)));
                    }
                    if let Some(l) = slice.last {
                        last = Some(last.map_or(l, |cur| cur.max(l)));
                    }
                    slice.counts.clone()
                } else {
                    BehaviorCounts {
                        runtime_sessions: runtime_supported.then_some(0),
                        ungoverned_first_sessions: runtime_supported.then_some(0),
                        ..BehaviorCounts::default()
                    }
                };
                let refusal_rate = behavior.refusal_rate();
                let failure_rate = behavior.failure_rate();
                let ungoverned_first_share = behavior.ungoverned_first_share();
                rows.push(SummaryModelRow {
                    model,
                    delivery,
                    behavior,
                    refusal_rate,
                    failure_rate,
                    ungoverned_first_share,
                });
            }

            let (Some(first), Some(last)) = (first, last) else {
                continue;
            };
            let changed_by = changed_by_for(fp.as_deref(), &changes);
            windows.push(SummaryWindow {
                fingerprint: fp,
                first,
                last,
                changed_by,
                process_changed_from_previous: false,
                model_changed_from_previous: false,
                models: rows,
            });
        }
        windows.sort_by(|a, b| (a.first, &a.fingerprint).cmp(&(b.first, &b.fingerprint)));
        // Annotate process change vs model change between consecutive windows.
        for i in 1..windows.len() {
            let prev_fp = windows[i - 1].fingerprint.as_deref();
            let cur_fp = windows[i].fingerprint.as_deref();
            if let (Some(a), Some(b)) = (prev_fp, cur_fp)
                && a != b
            {
                windows[i].process_changed_from_previous = true;
            }
            let prev_models: BTreeSet<&Model> = windows[i - 1]
                .models
                .iter()
                .map(|r| &r.model)
                .filter(|m| **m != Model::Human)
                .collect();
            let cur_models: BTreeSet<&Model> = windows[i]
                .models
                .iter()
                .map(|r| &r.model)
                .filter(|m| **m != Model::Human)
                .collect();
            if !prev_models.is_empty() && !cur_models.is_empty() && prev_models != cur_models {
                windows[i].model_changed_from_previous = true;
            }
        }
        scope_groups.push(SummaryScopeGroup { scope, windows });
    }

    if any_unknown_model {
        limitations.push(
            "Some evidence came from sessions whose model was not reported; those rows appear under `unknown`."
                .to_owned(),
        );
    }
    if any_unfingerprinted {
        limitations.push(
            "Some evidence carries no eval fingerprint and is grouped under `no eval fingerprint`."
                .to_owned(),
        );
    }

    SummaryData {
        scopes: scope_groups,
    }
}

pub(super) fn changed_by_for(
    fp: Option<&str>,
    changes: &ChangePoints,
) -> Vec<(ProjectSlug, CommitSha)> {
    fp.and_then(|f| changes.by_fingerprint.get(f))
        .map(|points| {
            points
                .iter()
                .map(|(_, project, commit)| (project.clone(), commit.clone()))
                .collect()
        })
        .unwrap_or_default()
}
