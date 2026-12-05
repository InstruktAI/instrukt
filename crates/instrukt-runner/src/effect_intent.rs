//! Durable pre-effect intent and settlement home for bounded external effects
//! other than starting a session
//! (`project/instrukt/spec/feature/runner/external-effect-intent`).
//!
//! Owned by the `runner` bounded context over `state/effect-intents.db` under
//! `state/effect-intents.lock`, isolating external-effect writers from
//! `state/instrukt.db` (`state/writer.lock`) while keeping active deduplication
//! and reconciliation state structurally separate from retired history.

mod _codec;
mod _model;
mod _store;
#[cfg(test)]
mod _tests;

pub use _model::{
    BeginOutcome, EffectIntent, EffectIntentError, EffectKey, HistoryFilter, NewEffectIntent,
    PendingFilter, PendingIntent, RetiredIntent, RetiredOutcome, ScopeRetirement, SettledIntent,
    Settlement, SettlementSource,
};
pub use _store::{
    DEFAULT_HISTORY_RETENTION, DEFAULT_PRUNE_BATCH, EffectIntentStore, get, list_by_scope,
    list_history, list_pending, store,
};
