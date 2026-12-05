//! Private SQLite row encoding and decoding for `state/effect-intents.db`.

use instrukt_core::state_db::rusqlite::{self, Row, params};
use jiff::Timestamp;

use super::{
    EffectIntent, EffectIntentError, EffectKey, PendingIntent, RetiredIntent, RetiredOutcome,
    SettledIntent, SettlementSource,
};

pub(super) const ACTIVE_COLUMNS: &str = "system, target, kind, idempotency_key, \
    reconciliation_marker, target_surface, scope_key, metadata, attempt_count, \
    created_at, last_attempt_at, last_error, state, settlement_source, \
    external_id, receipt_metadata, settled_at";

pub(super) const HISTORY_COLUMNS: &str = "system, target, kind, idempotency_key, \
    reconciliation_marker, target_surface, scope_key, metadata, attempt_count, \
    created_at, last_attempt_at, last_error, id, outcome, settlement_source, \
    external_id, receipt_metadata, settled_at, cancel_reason, retired_at";

pub(super) struct DecodedCore {
    pub(super) key: EffectKey,
    pub(super) reconciliation_marker: String,
    pub(super) target_surface: String,
    pub(super) scope_key: Option<String>,
    pub(super) metadata: Option<String>,
    pub(super) attempt_count: u32,
    pub(super) created_at: Timestamp,
    pub(super) last_attempt_at: Timestamp,
    pub(super) last_error: Option<String>,
}

impl DecodedCore {
    pub(super) fn from_pending(pending: PendingIntent) -> Self {
        Self {
            key: pending.key,
            reconciliation_marker: pending.reconciliation_marker,
            target_surface: pending.target_surface,
            scope_key: pending.scope_key,
            metadata: pending.metadata,
            attempt_count: pending.attempt_count,
            created_at: pending.created_at,
            last_attempt_at: pending.last_attempt_at,
            last_error: pending.last_error,
        }
    }

    pub(super) fn from_settled(settled: SettledIntent) -> Self {
        Self {
            key: settled.key,
            reconciliation_marker: settled.reconciliation_marker,
            target_surface: settled.target_surface,
            scope_key: settled.scope_key,
            metadata: settled.metadata,
            attempt_count: settled.attempt_count,
            created_at: settled.created_at,
            last_attempt_at: settled.last_attempt_at,
            last_error: None,
        }
    }

    pub(super) fn into_retired(
        self,
        id: i64,
        outcome: RetiredOutcome,
        retired_at: Timestamp,
    ) -> RetiredIntent {
        RetiredIntent {
            id,
            key: self.key,
            reconciliation_marker: self.reconciliation_marker,
            target_surface: self.target_surface,
            scope_key: self.scope_key,
            metadata: self.metadata,
            attempt_count: self.attempt_count,
            created_at: self.created_at,
            last_attempt_at: self.last_attempt_at,
            last_error: self.last_error,
            outcome,
            retired_at,
        }
    }
}

struct RawCore {
    system: String,
    target: String,
    kind: String,
    idempotency_key: String,
    reconciliation_marker: String,
    target_surface: String,
    scope_key: Option<String>,
    metadata: Option<String>,
    attempt_count: i64,
    created_at: String,
    last_attempt_at: String,
    last_error: Option<String>,
}

impl RawCore {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            system: row.get(0)?,
            target: row.get(1)?,
            kind: row.get(2)?,
            idempotency_key: row.get(3)?,
            reconciliation_marker: row.get(4)?,
            target_surface: row.get(5)?,
            scope_key: row.get(6)?,
            metadata: row.get(7)?,
            attempt_count: row.get(8)?,
            created_at: row.get(9)?,
            last_attempt_at: row.get(10)?,
            last_error: row.get(11)?,
        })
    }

    fn decode(self) -> Result<DecodedCore, EffectIntentError> {
        let key = EffectKey::new(
            &self.system,
            &self.target,
            &self.kind,
            &self.idempotency_key,
        )
        .map_err(|err| EffectIntentError::CorruptRecord(err.to_string()))?;
        let attempt_count = u32::try_from(self.attempt_count)
            .ok()
            .filter(|&count| count >= 1)
            .ok_or_else(|| {
                EffectIntentError::CorruptRecord(format!(
                    "invalid attempt_count `{}`",
                    self.attempt_count
                ))
            })?;
        Ok(DecodedCore {
            key,
            reconciliation_marker: self.reconciliation_marker,
            target_surface: self.target_surface,
            scope_key: self.scope_key,
            metadata: self.metadata,
            attempt_count,
            created_at: decode_timestamp("created_at", &self.created_at)?,
            last_attempt_at: decode_timestamp("last_attempt_at", &self.last_attempt_at)?,
            last_error: self.last_error,
        })
    }
}

pub(super) struct RawActiveRow {
    core: RawCore,
    state: String,
    settlement_source: Option<String>,
    external_id: Option<String>,
    receipt_metadata: Option<String>,
    settled_at: Option<String>,
}

impl RawActiveRow {
    pub(super) fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            core: RawCore::from_row(row)?,
            state: row.get(12)?,
            settlement_source: row.get(13)?,
            external_id: row.get(14)?,
            receipt_metadata: row.get(15)?,
            settled_at: row.get(16)?,
        })
    }

    pub(super) fn into_domain(self) -> Result<EffectIntent, EffectIntentError> {
        let core = self.core.decode()?;
        match self.state.as_str() {
            "pending" => Ok(EffectIntent::Pending(PendingIntent {
                key: core.key,
                reconciliation_marker: core.reconciliation_marker,
                target_surface: core.target_surface,
                scope_key: core.scope_key,
                metadata: core.metadata,
                attempt_count: core.attempt_count,
                created_at: core.created_at,
                last_attempt_at: core.last_attempt_at,
                last_error: core.last_error,
            })),
            "settled" => {
                let (source, settled_at) = decode_settlement_fields(
                    &core.key,
                    self.settlement_source.as_deref(),
                    self.settled_at.as_deref(),
                )?;
                Ok(EffectIntent::Settled(SettledIntent {
                    key: core.key,
                    reconciliation_marker: core.reconciliation_marker,
                    target_surface: core.target_surface,
                    scope_key: core.scope_key,
                    metadata: core.metadata,
                    attempt_count: core.attempt_count,
                    created_at: core.created_at,
                    last_attempt_at: core.last_attempt_at,
                    source,
                    external_id: self.external_id,
                    receipt_metadata: self.receipt_metadata,
                    settled_at,
                }))
            }
            other => Err(EffectIntentError::CorruptRecord(format!(
                "unknown active intent state `{other}` for {}",
                core.key
            ))),
        }
    }
}

pub(super) struct RawHistoryRow {
    core: RawCore,
    id: i64,
    outcome: String,
    settlement_source: Option<String>,
    external_id: Option<String>,
    receipt_metadata: Option<String>,
    settled_at: Option<String>,
    cancel_reason: Option<String>,
    retired_at: String,
}

impl RawHistoryRow {
    pub(super) fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            core: RawCore::from_row(row)?,
            id: row.get(12)?,
            outcome: row.get(13)?,
            settlement_source: row.get(14)?,
            external_id: row.get(15)?,
            receipt_metadata: row.get(16)?,
            settled_at: row.get(17)?,
            cancel_reason: row.get(18)?,
            retired_at: row.get(19)?,
        })
    }

    pub(super) fn into_domain(self) -> Result<RetiredIntent, EffectIntentError> {
        let core = self.core.decode()?;
        let retired_at = decode_timestamp("retired_at", &self.retired_at)?;
        let outcome = match self.outcome.as_str() {
            "settled" => {
                let (source, settled_at) = decode_settlement_fields(
                    &core.key,
                    self.settlement_source.as_deref(),
                    self.settled_at.as_deref(),
                )?;
                RetiredOutcome::Settled {
                    source,
                    external_id: self.external_id,
                    receipt_metadata: self.receipt_metadata,
                    settled_at,
                }
            }
            "cancelled" => {
                let reason = self.cancel_reason.ok_or_else(|| {
                    EffectIntentError::CorruptRecord(format!(
                        "retired cancelled intent {} ({}) is missing cancel_reason",
                        self.id, core.key
                    ))
                })?;
                RetiredOutcome::Cancelled { reason }
            }
            other => {
                return Err(EffectIntentError::CorruptRecord(format!(
                    "unknown retired outcome `{other}` for {} ({})",
                    self.id, core.key
                )));
            }
        };
        Ok(core.into_retired(self.id, outcome, retired_at))
    }
}

pub(super) fn insert_history_row(
    tx: &rusqlite::Transaction<'_>,
    core: &DecodedCore,
    outcome: &RetiredOutcome,
    retired_at: Timestamp,
    map_err: impl Fn(rusqlite::Error) -> EffectIntentError,
) -> Result<i64, EffectIntentError> {
    let (outcome_str, settlement_source, external_id, receipt_metadata, settled_at, cancel_reason) =
        match outcome {
            RetiredOutcome::Settled {
                source,
                external_id,
                receipt_metadata,
                settled_at,
            } => (
                "settled",
                Some(source.as_str()),
                external_id.as_deref(),
                receipt_metadata.as_deref(),
                Some(settled_at.to_string()),
                None,
            ),
            RetiredOutcome::Cancelled { reason } => {
                ("cancelled", None, None, None, None, Some(reason.as_str()))
            }
        };
    tx.execute(
        "INSERT INTO external_effect_history (
            system, target, kind, idempotency_key,
            reconciliation_marker, target_surface, scope_key, metadata,
            attempt_count, created_at, last_attempt_at, last_error,
            outcome, settlement_source, external_id, receipt_metadata,
            settled_at, cancel_reason, retired_at, retired_at_ms
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
            ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20
         )",
        params![
            core.key.system(),
            core.key.target(),
            core.key.kind(),
            core.key.idempotency_key(),
            core.reconciliation_marker,
            core.target_surface,
            core.scope_key,
            core.metadata,
            i64::from(core.attempt_count),
            core.created_at.to_string(),
            core.last_attempt_at.to_string(),
            core.last_error,
            outcome_str,
            settlement_source,
            external_id,
            receipt_metadata,
            settled_at,
            cancel_reason,
            retired_at.to_string(),
            retired_at.as_millisecond(),
        ],
    )
    .map_err(map_err)?;
    Ok(tx.last_insert_rowid())
}

fn decode_settlement_fields(
    key: &EffectKey,
    source_raw: Option<&str>,
    settled_at_raw: Option<&str>,
) -> Result<(SettlementSource, Timestamp), EffectIntentError> {
    let source = source_raw
        .and_then(SettlementSource::parse)
        .ok_or_else(|| {
            EffectIntentError::CorruptRecord(format!(
                "settled intent {key} has invalid settlement_source"
            ))
        })?;
    let settled_at_text = settled_at_raw.ok_or_else(|| {
        EffectIntentError::CorruptRecord(format!("settled intent {key} is missing settled_at"))
    })?;
    Ok((source, decode_timestamp("settled_at", settled_at_text)?))
}

fn decode_timestamp(field: &'static str, raw: &str) -> Result<Timestamp, EffectIntentError> {
    raw.parse::<Timestamp>().map_err(|err| {
        EffectIntentError::CorruptRecord(format!("invalid {field} timestamp `{raw}`: {err}"))
    })
}
