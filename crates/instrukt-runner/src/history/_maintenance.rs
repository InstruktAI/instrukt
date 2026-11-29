//! Reads and commits one cold-source batch without retaining a source transaction.
use instrukt_core::{home::Home, state_db::StoreDb};

use super::{_projection, HistoryError};
use crate::runtime::cold_text::{ColdTextSource, SourcePosition, TextChanges};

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
) -> Result<Batch, HistoryError> {
    let started = std::time::Instant::now();
    let TextChanges {
        conversations,
        position: next,
        has_more,
    } = source.text_since(position)?;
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
        tracing::debug!(event="history_extract_completed",source=source.identity(),loaded,position=?next,duration_ms=started.elapsed().as_millis() as u64);
    }
    Ok(Batch {
        loaded,
        position: next,
        has_more,
    })
}
