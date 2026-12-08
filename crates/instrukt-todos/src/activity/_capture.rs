//! Work's implementation of [`BehavioralExtraction`]: background capture of
//! compact runtime acts into `state/activity.db` and lock-free exact-revision
//! completion answers for thread retention
//! (`project/instrukt/spec/feature/work/runtime-activity`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::{Home, Opening};
use instrukt_runner::interfaces::{
    AttributionScope, BehavioralCompletion, BehavioralExtraction, CaptureBudget, CaptureSummary,
    CaptureTarget, ExecutionCoverage, ExtractionFacts,
};
use instrukt_runtime::behavioral::{ActivityPosition, BehavioralActivitySource};
use instrukt_runtime::{Capability, RuntimeError, RuntimeRegistry};

use super::{
    ActivityStore, CaptureBatchWrite, CapturePositionUpdate, CapturedSessionRow, EntryScope,
    ExaminedFacts, ExaminedRevisionRow, RuntimeActRow,
};
use crate::work::Clock;

/// Maximum sessions requested per runtime-adapter batch.
const BATCH_SESSIONS: usize = 64;

/// Work-owned behavioral extraction owner wired into `RunnerWiring`.
pub struct WorkBehavioralExtraction {
    home: Home,
    env: Env,
    clock: Clock,
    runtimes: RuntimeRegistry,
}

impl WorkBehavioralExtraction {
    pub fn new(home: Home, env: Env, clock: Clock, runtimes: RuntimeRegistry) -> Self {
        Self {
            home,
            env,
            clock,
            runtimes,
        }
    }
}

impl BehavioralExtraction for WorkBehavioralExtraction {
    fn completion(&self, request: &ExecutionCoverage) -> BehavioralCompletion {
        let quiet = self.home.opened(Opening::Quiet);
        let config = match Configuration::load_global(&quiet) {
            Ok(config) => config,
            Err(error) => {
                return BehavioralCompletion::Failed {
                    detail: format!("cannot load global configuration: {error}"),
                };
            }
        };
        if !config.runner_runtime_configured().unwrap_or(false) {
            return BehavioralCompletion::Unsupported;
        }
        let Ok(runtime) = config.runner_runtime() else {
            return BehavioralCompletion::Unsupported;
        };
        let Ok(adapter) = self.runtimes.adapter(runtime.name(), &self.env) else {
            return BehavioralCompletion::Unsupported;
        };
        if !adapter.supports(Capability::BehavioralActivity) {
            return BehavioralCompletion::Unsupported;
        }
        completion_from_store(&self.home, request)
    }

    fn capture(
        &self,
        home: &Home,
        env: &Env,
        runtimes: &RuntimeRegistry,
        targets: &[CaptureTarget],
        budget: CaptureBudget,
    ) -> Result<CaptureSummary, String> {
        if targets.is_empty() || budget.max_sessions == 0 {
            return Ok(CaptureSummary::Completed {
                sessions: 0,
                acts: 0,
            });
        }
        let quiet = home.opened(Opening::Quiet);
        let config = Configuration::load_global(&quiet)
            .map_err(|error| format!("cannot load global configuration: {error}"))?;
        if !config.runner_runtime_configured().unwrap_or(false) {
            return Ok(CaptureSummary::Unsupported);
        }
        let Ok(runtime) = config.runner_runtime() else {
            return Ok(CaptureSummary::Unsupported);
        };
        let adapter = match runtimes.adapter(runtime.name(), env) {
            Ok(adapter) => adapter,
            Err(RuntimeError::MissingCapability { .. }) => {
                return Ok(CaptureSummary::Unsupported);
            }
            Err(error) => return Err(error.to_string()),
        };
        let source = match adapter.behavioral_activity_source(home, env) {
            Ok(source) => source,
            Err(RuntimeError::MissingCapability { .. }) => {
                return Ok(CaptureSummary::Unsupported);
            }
            Err(error) => return Err(error.to_string()),
        };
        capture_from_source(home, source.as_ref(), &self.clock, targets, budget)
    }
}

fn completion_from_store(home: &Home, request: &ExecutionCoverage) -> BehavioralCompletion {
    let conn = match ActivityStore::read_snapshot(home) {
        Ok(Some(conn)) => conn,
        Ok(None) => return BehavioralCompletion::Pending,
        Err(error) => {
            return BehavioralCompletion::Failed {
                detail: error.to_string(),
            };
        }
    };
    if request.members.is_empty() {
        return BehavioralCompletion::Pending;
    }
    let mut any_retained = false;
    for (session, expected_rev) in &request.members {
        let examined = match ActivityStore::examined_revision_on(
            &conn,
            &request.home,
            &request.source,
            request.incarnation.as_str(),
            &session.to_string(),
        ) {
            Ok(examined) => examined,
            Err(error) => {
                return BehavioralCompletion::Failed {
                    detail: error.to_string(),
                };
            }
        };
        match examined {
            Some(row) if row.execution_revision == expected_rev.as_str() => {
                if row.facts == ExaminedFacts::Retained {
                    any_retained = true;
                }
            }
            _ => return BehavioralCompletion::Pending,
        }
    }
    BehavioralCompletion::Completed {
        coverage: request.clone(),
        reference: format!(
            "activity:{}:{}",
            request.source,
            request.incarnation.as_str()
        ),
        facts: if any_retained {
            ExtractionFacts::Retained
        } else {
            ExtractionFacts::ExaminedEmpty
        },
    }
}

fn capture_from_source(
    home: &Home,
    source: &dyn BehavioralActivitySource,
    clock: &Clock,
    targets: &[CaptureTarget],
    budget: CaptureBudget,
) -> Result<CaptureSummary, String> {
    let mut scope_map = BTreeMap::new();
    let mut checkouts = Vec::new();
    for target in targets {
        let scope = match &target.scope {
            AttributionScope::Project(slug) => EntryScope::Project(slug.clone()),
            AttributionScope::Company(slug) => EntryScope::Company(slug.clone()),
            AttributionScope::Platform => EntryScope::Global,
        };
        let canonical = canonical_or_raw(&target.checkout);
        scope_map.insert(canonical.clone(), scope.clone());
        scope_map.insert(target.checkout.clone(), scope);
        if !checkouts.contains(&canonical) {
            checkouts.push(canonical);
        }
    }

    let source_id = source.source_identity().to_owned();
    let saved = ActivityStore::latest_capture_position(home, &source_id)
        .map_err(|error| error.to_string())?;
    let mut expected_incarnation = saved.as_ref().map(|(inc, _)| inc.clone());
    let mut position = saved.map(|(_, pos)| ActivityPosition(pos));

    let mut total_sessions = 0usize;
    let mut total_acts = 0usize;
    let home_str = home.root().to_string_lossy().into_owned();

    while total_sessions < budget.max_sessions && Instant::now() < budget.deadline {
        let remaining = budget.max_sessions - total_sessions;
        let limit = BATCH_SESSIONS.min(remaining).max(1);
        let batch = source
            .read_changes(&checkouts, position.as_ref(), limit)
            .map_err(|error| error.to_string())?;

        // If the runtime store incarnation changed since the saved cursor,
        // discard the stale cursor and re-read from the beginning.
        if let Some(expected) = expected_incarnation.as_deref()
            && expected != batch.incarnation.as_str()
        {
            expected_incarnation = None;
            position = None;
            continue;
        }
        expected_incarnation = Some(batch.incarnation.as_str().to_owned());

        if batch.sessions.is_empty() {
            break;
        }

        let now = clock();
        let incarnation_str = batch.incarnation.as_str().to_owned();
        let mut session_rows = Vec::with_capacity(batch.sessions.len());
        let mut act_rows = Vec::new();
        let mut examined_rows = Vec::new();
        let mut any_unsettled = false;

        for session in &batch.sessions {
            let session_id = session.session.to_string();
            let scope = resolve_scope(&session.checkout, &scope_map);
            session_rows.push(CapturedSessionRow {
                session_id: session_id.clone(),
                source: source_id.clone(),
                incarnation: incarnation_str.clone(),
                scope,
                provider: session.provider.clone(),
                model: session.model.clone(),
                model_version: session.model_version.clone(),
                updated_at: now,
            });
            for act in &session.acts {
                act_rows.push(RuntimeActRow {
                    session_id: session_id.clone(),
                    native_item_id: act.native_item_id.clone(),
                    kind: act.kind,
                    target: act.target.clone(),
                    status: act.status,
                    exit_code: act.exit_code,
                    occurred_at: act.occurred_at,
                });
            }
            if session.settled {
                let facts = if session.acts.is_empty() {
                    ExaminedFacts::ExaminedEmpty
                } else {
                    ExaminedFacts::Retained
                };
                examined_rows.push(ExaminedRevisionRow {
                    home: home_str.clone(),
                    source: source_id.clone(),
                    incarnation: incarnation_str.clone(),
                    session_id,
                    execution_revision: session.execution_revision.as_str().to_owned(),
                    facts,
                    examined_at: now,
                });
            } else {
                any_unsettled = true;
            }
        }

        let pos_update = (!any_unsettled).then(|| CapturePositionUpdate {
            source: &source_id,
            incarnation: &incarnation_str,
            position: batch.next_position.as_str(),
            updated_at: now,
        });
        ActivityStore::commit_capture_batch(
            home,
            &CaptureBatchWrite {
                sessions: &session_rows,
                acts: &act_rows,
                examined: &examined_rows,
                position: pos_update,
            },
        )
        .map_err(|error| error.to_string())?;

        total_sessions += session_rows.len();
        total_acts += act_rows.len();

        if !batch.more || any_unsettled {
            break;
        }
        position = Some(batch.next_position);
    }

    Ok(CaptureSummary::Completed {
        sessions: total_sessions,
        acts: total_acts,
    })
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn resolve_scope(checkout: &Path, map: &BTreeMap<PathBuf, EntryScope>) -> EntryScope {
    if let Some(scope) = map.get(checkout) {
        return scope.clone();
    }
    let canonical = canonical_or_raw(checkout);
    if let Some(scope) = map.get(&canonical) {
        return scope.clone();
    }
    EntryScope::Global
}
