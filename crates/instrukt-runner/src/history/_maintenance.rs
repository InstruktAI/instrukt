//! Reads and commits one cold-source batch without retaining a source transaction.
use instrukt_core::{
    config::Env,
    home::Home,
    state_db::{
        StoreDb,
        rusqlite::{OptionalExtension, params},
    },
};

use super::{
    _capture::SelectionRevision,
    _db, _projection,
    _requests::{self, ExtractionStatus},
    _selection, Extraction, HistoryError, Sources,
};
use crate::runtime::cold_text::{ColdTextSource, SourcePosition, TextChanges};

/// Bounds work between atomic batches; individual existing schema/reclaim steps
/// retain their established transaction boundary.
pub(super) struct Budget {
    until: std::time::Instant,
    stopped: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}
impl Budget {
    pub fn new() -> Self {
        Self {
            until: std::time::Instant::now() + std::time::Duration::from_secs(120),
            stopped: None,
        }
    }
    fn cancelled(&self) -> bool {
        self.stopped
            .as_ref()
            .is_some_and(|stopped| stopped.load(std::sync::atomic::Ordering::Acquire))
    }
    pub(super) fn with_stop(stopped: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self {
            stopped: Some(stopped),
            ..Self::new()
        }
    }
    pub fn check(&self) -> Result<(), HistoryError> {
        if std::time::Instant::now() >= self.until || self.cancelled() {
            Err(HistoryError::Pending)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maintenance {
    Settled,
    Pending,
}

/// Sole history writer entry, shared by periodic supervision and private workers.
pub fn maintain(
    home: &Home,
    env: &Env,
    sources: &Sources,
    now: jiff::Timestamp,
) -> Result<Maintenance, HistoryError> {
    supervised(home, env, sources, now, Budget::new())
}

pub(super) fn supervised(
    home: &Home,
    env: &Env,
    sources: &Sources,
    now: jiff::Timestamp,
    budget: Budget,
) -> Result<Maintenance, HistoryError> {
    if !super::enabled(home)? {
        return Ok(Maintenance::Settled);
    }
    let result = match pass(home, env, sources, now, &budget) {
        Err(HistoryError::Pending) => Ok(Maintenance::Pending),
        Err(error) if error.contended() => {
            tracing::debug!(event="history_maintenance_contended",%error);
            return Ok(Maintenance::Settled);
        }
        result => result,
    };
    if budget.cancelled() {
        return result;
    }
    match &result {
        Ok(_) => {
            crate::state::worker_state(home, "history-extraction", None);
        }
        Err(error) => {
            crate::state::worker_state(home, "history-extraction", Some(&error.to_string()));
        }
    }
    result
}

fn pass(
    home: &Home,
    env: &Env,
    sources: &Sources,
    now: jiff::Timestamp,
    budget: &Budget,
) -> Result<Maintenance, HistoryError> {
    let mut db = match _db::open_with_budget(home, budget) {
        Ok(db) => db,
        Err(HistoryError::Pending) => return Ok(Maintenance::Pending),
        Err(error) => return Err(error),
    };
    budget.check()?;
    if !super::enabled(home)? {
        return Ok(Maintenance::Settled);
    }
    let requests = _requests::requests(home)?;
    let source = match super::source(home, env, &sources.runtimes) {
        Ok(source) => source,
        Err(error) => {
            for (_, source) in &requests {
                _requests::record(
                    &mut db,
                    &requests,
                    source,
                    ExtractionStatus::Failed {
                        detail: error.public_message().into_owned(),
                    },
                )?;
            }
            return Err(error);
        }
    };
    for (_, requested_source) in requests
        .iter()
        .filter(|(_, requested)| requested != source.identity())
    {
        _requests::record(
            &mut db,
            &requests,
            requested_source,
            ExtractionStatus::Failed {
                detail: "the selected runtime source changed; request a new extraction".into(),
            },
        )?;
    }
    let due: Option<i64> = db
        .conn()
        .query_row(
            "SELECT next_due FROM history_maintenance WHERE source=?1",
            [source.identity()],
            |r| r.get(0),
        )
        .optional()?;
    let mut requested = false;
    for (receipt, requested_source) in &requests {
        if requested_source == source.identity()
            && _requests::stored_outcome(db.conn(), receipt)?.is_none()
        {
            requested = true;
            break;
        }
    }
    if !requested && due.is_some_and(|due| due > now.as_second()) {
        return Ok(Maintenance::Settled);
    }
    let result = drain(home, env, sources, source.as_ref(), &mut db, budget);
    let (status, delay) = match &result {
        Ok(report) => (
            Some(ExtractionStatus::Completed {
                report: report.clone(),
            }),
            600,
        ),
        Err(HistoryError::Pending) => (None, 0),
        Err(error) => {
            tracing::warn!(event="history_maintenance_failed",source=source.identity(),%error);
            (
                Some(ExtractionStatus::Failed {
                    detail: error.public_message().into_owned(),
                }),
                60,
            )
        }
    };
    if let Some(status) = status {
        _requests::record(&mut db, &requests, source.identity(), status)?;
    }
    db.write(|tx| -> Result<(),HistoryError> {tx.execute("INSERT INTO history_maintenance VALUES(?1,?2) ON CONFLICT(source) DO UPDATE SET next_due=excluded.next_due",params![source.identity(),now.as_second()+delay])?;Ok(())})?;
    match result {
        Err(HistoryError::Pending) => Ok(Maintenance::Pending),
        other => other.map(|_| Maintenance::Settled),
    }
}

fn drain(
    home: &Home,
    env: &Env,
    sources: &Sources,
    source: &dyn ColdTextSource,
    db: &mut StoreDb,
    budget: &Budget,
) -> Result<Extraction, HistoryError> {
    let membership = sources
        .company
        .cold_membership(home)
        .map_err(|error| HistoryError::Source(error.to_string()))?;
    if membership.home() != home.root() {
        return Err(HistoryError::Source(
            "company membership belongs to another home".into(),
        ));
    }
    _selection::migrate(
        &_selection::Context {
            home,
            env,
            runtimes: &sources.runtimes,
            membership: membership.as_ref(),
            budget,
        },
        db,
    )?;
    let mut position = _projection::position(
        db,
        source.identity(),
        &SelectionRevision::current(membership.revision()),
    )?;
    let mut report = Extraction::default();
    loop {
        budget.check()?;
        let batch = ingest(
            home,
            db,
            source,
            position.as_ref(),
            membership.as_ref(),
            budget,
        )?;
        report.loaded += batch.loaded;
        report.position = serde_json::to_value(&batch.position)?;
        position = Some(batch.position);
        if !batch.has_more {
            return Ok(report);
        }
    }
}

pub(super) struct Batch {
    pub loaded: usize,
    pub position: SourcePosition,
    pub has_more: bool,
}

pub(super) fn ingest(
    home: &Home,
    db: &mut StoreDb,
    source: &dyn ColdTextSource,
    position: Option<&SourcePosition>,
    membership: &dyn crate::interfaces::ColdMembership,
    budget: &Budget,
) -> Result<Batch, HistoryError> {
    let started = std::time::Instant::now();
    let TextChanges {
        conversations,
        position: next,
        has_more,
    } = source.text_since(position)?;
    budget.check()?;
    let changed = position != Some(&next);
    let loaded = _projection::apply(
        home,
        db,
        source.identity(),
        conversations,
        &next,
        membership,
    )?;
    if changed || loaded > 0 {
        tracing::debug!(event="history_extract_completed",source=source.identity(),loaded,position_reference=%next.reference(),duration_ms=started.elapsed().as_millis() as u64);
    }
    Ok(Batch {
        loaded,
        position: next,
        has_more,
    })
}
