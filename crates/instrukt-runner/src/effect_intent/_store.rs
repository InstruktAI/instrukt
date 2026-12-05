//! Write-isolated SQLite store and lock-free read surface for the
//! external-effect intent home (`state/effect-intents.db` under
//! `state/effect-intents.lock`).

use std::path::Path;
use std::time::Duration;

use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::{self, Connection, OptionalExtension, Row, params};
use instrukt_core::state_db::{Schema, Store, StoreDb, StoreError, StoreLock};
use jiff::{SignedDuration, Timestamp};

use super::_model::{MAX_IDENTIFIER_LEN, MAX_TEXT_LEN, validate_text, validate_token};
use super::{
    BeginOutcome, EffectIntent, EffectIntentError, EffectKey, HistoryFilter, NewEffectIntent,
    PendingFilter, PendingIntent, RetiredIntent, RetiredOutcome, ScopeRetirement, SettledIntent,
    Settlement, SettlementSource,
};

const NAME: &str = "the external-effect intent store";

/// Bounded wait for `state/effect-intents.lock`. Writers hold the lock only
/// across short local SQLite transactions and never across external I/O.
const LOCK_TIMEOUT: Duration = Duration::from_secs(30);

/// Default retention window for retired history entries before age-based
/// pruning deletes them.
pub const DEFAULT_HISTORY_RETENTION: SignedDuration = SignedDuration::from_hours(30 * 24);

/// Default maximum number of retired history entries deleted in one bounded
/// pruning call.
pub const DEFAULT_PRUNE_BATCH: usize = 500;

const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(1),
    create: include_str!("schema-v1.sql"),
    migrations: &[],
};

const ACTIVE_COLUMNS: &str = "system, target, kind, idempotency_key, \
    reconciliation_marker, target_surface, scope_key, metadata, attempt_count, \
    created_at, last_attempt_at, last_error, state, settlement_source, \
    external_id, receipt_metadata, settled_at";

const HISTORY_COLUMNS: &str = "system, target, kind, idempotency_key, \
    reconciliation_marker, target_surface, scope_key, metadata, attempt_count, \
    created_at, last_attempt_at, last_error, id, outcome, settlement_source, \
    external_id, receipt_metadata, settled_at, cancel_reason, retired_at";

/// Store descriptor for `state/effect-intents.db` under
/// `state/effect-intents.lock`, registered with runner's upgrade boundary.
pub fn store(home: &Home) -> Store {
    Store {
        name: NAME,
        file: home.effect_intents_db_file(),
        lock: StoreLock::Exclusive(home.effect_intents_lock_file(), LOCK_TIMEOUT),
        schema: SCHEMA,
    }
}

fn sqlite_err(path: &Path) -> impl Fn(rusqlite::Error) -> EffectIntentError + '_ {
    move |source| {
        EffectIntentError::Store(StoreError::Sqlite {
            store: NAME,
            path: path.to_path_buf(),
            source,
        })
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

struct DecodedCore {
    key: EffectKey,
    reconciliation_marker: String,
    target_surface: String,
    scope_key: Option<String>,
    metadata: Option<String>,
    attempt_count: u32,
    created_at: Timestamp,
    last_attempt_at: Timestamp,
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

struct RawActiveRow {
    core: RawCore,
    state: String,
    settlement_source: Option<String>,
    external_id: Option<String>,
    receipt_metadata: Option<String>,
    settled_at: Option<String>,
}

impl RawActiveRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            core: RawCore::from_row(row)?,
            state: row.get(12)?,
            settlement_source: row.get(13)?,
            external_id: row.get(14)?,
            receipt_metadata: row.get(15)?,
            settled_at: row.get(16)?,
        })
    }

    fn into_domain(self) -> Result<EffectIntent, EffectIntentError> {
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

struct RawHistoryRow {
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
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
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

    fn into_domain(self) -> Result<RetiredIntent, EffectIntentError> {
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
        Ok(RetiredIntent {
            id: self.id,
            key: core.key,
            reconciliation_marker: core.reconciliation_marker,
            target_surface: core.target_surface,
            scope_key: core.scope_key,
            metadata: core.metadata,
            attempt_count: core.attempt_count,
            created_at: core.created_at,
            last_attempt_at: core.last_attempt_at,
            last_error: core.last_error,
            outcome,
            retired_at,
        })
    }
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

fn load_active(
    conn: &Connection,
    path: &Path,
    key: &EffectKey,
) -> Result<Option<EffectIntent>, EffectIntentError> {
    let query = format!(
        "SELECT {ACTIVE_COLUMNS} FROM external_effect_intents \
         WHERE system = ?1 AND target = ?2 AND kind = ?3 AND idempotency_key = ?4"
    );
    let raw = conn
        .query_row(
            &query,
            params![
                key.system(),
                key.target(),
                key.kind(),
                key.idempotency_key()
            ],
            RawActiveRow::from_row,
        )
        .optional()
        .map_err(sqlite_err(path))?;
    raw.map(RawActiveRow::into_domain).transpose()
}

fn expect_pending(
    conn: &Connection,
    path: &Path,
    key: &EffectKey,
) -> Result<PendingIntent, EffectIntentError> {
    match load_active(conn, path, key)? {
        None => Err(EffectIntentError::NotFound { key: key.clone() }),
        Some(EffectIntent::Settled(settled)) => Err(EffectIntentError::AlreadySettled {
            key: key.clone(),
            external_id: settled.external_id,
        }),
        Some(EffectIntent::Pending(pending)) => Ok(pending),
    }
}

fn insert_history_row(
    tx: &rusqlite::Transaction<'_>,
    path: &Path,
    core: &DecodedCore,
    outcome: &RetiredOutcome,
    retired_at: Timestamp,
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
    .map_err(sqlite_err(path))?;
    Ok(tx.last_insert_rowid())
}

/// Exclusive write handle to `state/effect-intents.db` under
/// `state/effect-intents.lock`.
///
/// Callers must acquire this handle only for short local transactions and must
/// never hold it across external network I/O or nest it with `state/writer.lock`.
#[derive(Debug)]
pub struct EffectIntentStore {
    db: StoreDb,
}

impl EffectIntentStore {
    /// Acquires `state/effect-intents.lock` and opens `state/effect-intents.db`,
    /// creating the V1 schema if absent and refusing incompatible versions or
    /// symlinks fail-closed.
    pub fn open(home: &Home) -> Result<Self, EffectIntentError> {
        Ok(Self {
            db: StoreDb::open(&store(home))?,
        })
    }

    /// Atomically records a new `pending` intent if absent, or returns the
    /// existing `pending` or `settled` record untouched without overwriting its
    /// reconciliation marker, target surface, or receipt.
    pub fn begin(
        &mut self,
        intent: &NewEffectIntent,
        now: Timestamp,
    ) -> Result<BeginOutcome, EffectIntentError> {
        let path = self.db.path().to_path_buf();
        self.db.write(|tx| {
            if let Some(existing) = load_active(tx, &path, intent.key())? {
                return Ok(match existing {
                    EffectIntent::Pending(pending) => BeginOutcome::AlreadyPending(pending),
                    EffectIntent::Settled(settled) => BeginOutcome::AlreadySettled(settled),
                });
            }
            let now_str = now.to_string();
            tx.execute(
                "INSERT INTO external_effect_intents (
                    system, target, kind, idempotency_key, state,
                    reconciliation_marker, target_surface, scope_key, metadata,
                    attempt_count, created_at, last_attempt_at, last_error,
                    settlement_source, external_id, receipt_metadata, settled_at
                 ) VALUES (
                    ?1, ?2, ?3, ?4, 'pending', ?5, ?6, ?7, ?8,
                    1, ?9, ?9, NULL, NULL, NULL, NULL, NULL
                 )",
                params![
                    intent.key().system(),
                    intent.key().target(),
                    intent.key().kind(),
                    intent.key().idempotency_key(),
                    intent.reconciliation_marker(),
                    intent.target_surface(),
                    intent.scope_key(),
                    intent.metadata(),
                    now_str,
                ],
            )
            .map_err(sqlite_err(&path))?;
            Ok(BeginOutcome::Recorded(PendingIntent {
                key: intent.key().clone(),
                reconciliation_marker: intent.reconciliation_marker().to_owned(),
                target_surface: intent.target_surface().to_owned(),
                scope_key: intent.scope_key().map(str::to_owned),
                metadata: intent.metadata().map(str::to_owned),
                attempt_count: 1,
                created_at: now,
                last_attempt_at: now,
                last_error: None,
            }))
        })
    }

    /// Records a confirmed retry attempt on an active `pending` intent:
    /// increments `attempt_count`, updates `last_attempt_at`, and clears
    /// `last_error`.
    pub fn record_retry(
        &mut self,
        key: &EffectKey,
        now: Timestamp,
    ) -> Result<PendingIntent, EffectIntentError> {
        let path = self.db.path().to_path_buf();
        self.db.write(|tx| {
            let mut pending = expect_pending(tx, &path, key)?;
            let next_attempt = pending.attempt_count.checked_add(1).ok_or_else(|| {
                EffectIntentError::CorruptRecord(format!(
                    "attempt_count overflow for external-effect intent {key}"
                ))
            })?;
            tx.execute(
                "UPDATE external_effect_intents
                 SET attempt_count = ?1, last_attempt_at = ?2, last_error = NULL
                 WHERE system = ?3 AND target = ?4 AND kind = ?5 AND idempotency_key = ?6
                   AND state = 'pending'",
                params![
                    i64::from(next_attempt),
                    now.to_string(),
                    key.system(),
                    key.target(),
                    key.kind(),
                    key.idempotency_key(),
                ],
            )
            .map_err(sqlite_err(&path))?;
            pending.attempt_count = next_attempt;
            pending.last_attempt_at = now;
            pending.last_error = None;
            Ok(pending)
        })
    }

    /// Records a transient lookup or external call failure summary on an active
    /// `pending` intent, leaving it unsettled for a subsequent recovery pass.
    pub fn record_failure(
        &mut self,
        key: &EffectKey,
        reason: &str,
        now: Timestamp,
    ) -> Result<PendingIntent, EffectIntentError> {
        let reason = validate_text("reason", reason, MAX_TEXT_LEN)?;
        let path = self.db.path().to_path_buf();
        self.db.write(|tx| {
            let mut pending = expect_pending(tx, &path, key)?;
            tx.execute(
                "UPDATE external_effect_intents
                 SET last_error = ?1, last_attempt_at = ?2
                 WHERE system = ?3 AND target = ?4 AND kind = ?5 AND idempotency_key = ?6
                   AND state = 'pending'",
                params![
                    reason,
                    now.to_string(),
                    key.system(),
                    key.target(),
                    key.kind(),
                    key.idempotency_key(),
                ],
            )
            .map_err(sqlite_err(&path))?;
            pending.last_error = Some(reason);
            pending.last_attempt_at = now;
            Ok(pending)
        })
    }

    /// Transitions an active `pending` intent to `settled` with direct or
    /// reconciled provenance. Refuses missing or already-settled intents.
    pub fn settle(
        &mut self,
        key: &EffectKey,
        settlement: &Settlement,
        now: Timestamp,
    ) -> Result<SettledIntent, EffectIntentError> {
        let path = self.db.path().to_path_buf();
        self.db.write(|tx| {
            let pending = expect_pending(tx, &path, key)?;
            tx.execute(
                "UPDATE external_effect_intents
                 SET state = 'settled', last_error = NULL, settlement_source = ?1,
                     external_id = ?2, receipt_metadata = ?3, settled_at = ?4
                 WHERE system = ?5 AND target = ?6 AND kind = ?7 AND idempotency_key = ?8
                   AND state = 'pending'",
                params![
                    settlement.source().as_str(),
                    settlement.external_id(),
                    settlement.receipt_metadata(),
                    now.to_string(),
                    key.system(),
                    key.target(),
                    key.kind(),
                    key.idempotency_key(),
                ],
            )
            .map_err(sqlite_err(&path))?;
            Ok(SettledIntent {
                key: pending.key,
                reconciliation_marker: pending.reconciliation_marker,
                target_surface: pending.target_surface,
                scope_key: pending.scope_key,
                metadata: pending.metadata,
                attempt_count: pending.attempt_count,
                created_at: pending.created_at,
                last_attempt_at: pending.last_attempt_at,
                source: settlement.source(),
                external_id: settlement.external_id().map(str::to_owned),
                receipt_metadata: settlement.receipt_metadata().map(str::to_owned),
                settled_at: now,
            })
        })
    }

    /// Atomically moves a `pending` intent out of active state into retired
    /// history with outcome `cancelled`, freeing the key for future valid
    /// requests. Refuses missing or already-settled intents.
    pub fn cancel_pending(
        &mut self,
        key: &EffectKey,
        reason: &str,
        now: Timestamp,
    ) -> Result<RetiredIntent, EffectIntentError> {
        let reason = validate_text("reason", reason, MAX_TEXT_LEN)?;
        let path = self.db.path().to_path_buf();
        self.db.write(|tx| {
            let pending = expect_pending(tx, &path, key)?;
            tx.execute(
                "DELETE FROM external_effect_intents
                 WHERE system = ?1 AND target = ?2 AND kind = ?3 AND idempotency_key = ?4
                   AND state = 'pending'",
                params![
                    key.system(),
                    key.target(),
                    key.kind(),
                    key.idempotency_key(),
                ],
            )
            .map_err(sqlite_err(&path))?;
            let core = DecodedCore {
                key: pending.key,
                reconciliation_marker: pending.reconciliation_marker,
                target_surface: pending.target_surface,
                scope_key: pending.scope_key,
                metadata: pending.metadata,
                attempt_count: pending.attempt_count,
                created_at: pending.created_at,
                last_attempt_at: pending.last_attempt_at,
                last_error: pending.last_error,
            };
            let outcome = RetiredOutcome::Cancelled { reason };
            let id = insert_history_row(tx, &path, &core, &outcome, now)?;
            Ok(RetiredIntent {
                id,
                key: core.key,
                reconciliation_marker: core.reconciliation_marker,
                target_surface: core.target_surface,
                scope_key: core.scope_key,
                metadata: core.metadata,
                attempt_count: core.attempt_count,
                created_at: core.created_at,
                last_attempt_at: core.last_attempt_at,
                last_error: core.last_error,
                outcome,
                retired_at: now,
            })
        })
    }

    /// Atomically moves a single active `settled` receipt into retired history.
    /// Refuses missing intents (`NotFound`) and active `pending` intents
    /// (`StillPending`).
    pub fn retire(
        &mut self,
        key: &EffectKey,
        now: Timestamp,
    ) -> Result<RetiredIntent, EffectIntentError> {
        let path = self.db.path().to_path_buf();
        self.db.write(|tx| {
            let settled = match load_active(tx, &path, key)? {
                None => return Err(EffectIntentError::NotFound { key: key.clone() }),
                Some(EffectIntent::Pending(_)) => {
                    return Err(EffectIntentError::StillPending { key: key.clone() });
                }
                Some(EffectIntent::Settled(settled)) => settled,
            };
            tx.execute(
                "DELETE FROM external_effect_intents
                 WHERE system = ?1 AND target = ?2 AND kind = ?3 AND idempotency_key = ?4
                   AND state = 'settled'",
                params![
                    key.system(),
                    key.target(),
                    key.kind(),
                    key.idempotency_key(),
                ],
            )
            .map_err(sqlite_err(&path))?;
            let core = DecodedCore {
                key: settled.key,
                reconciliation_marker: settled.reconciliation_marker,
                target_surface: settled.target_surface,
                scope_key: settled.scope_key,
                metadata: settled.metadata,
                attempt_count: settled.attempt_count,
                created_at: settled.created_at,
                last_attempt_at: settled.last_attempt_at,
                last_error: None,
            };
            let outcome = RetiredOutcome::Settled {
                source: settled.source,
                external_id: settled.external_id,
                receipt_metadata: settled.receipt_metadata,
                settled_at: settled.settled_at,
            };
            let id = insert_history_row(tx, &path, &core, &outcome, now)?;
            Ok(RetiredIntent {
                id,
                key: core.key,
                reconciliation_marker: core.reconciliation_marker,
                target_surface: core.target_surface,
                scope_key: core.scope_key,
                metadata: core.metadata,
                attempt_count: core.attempt_count,
                created_at: core.created_at,
                last_attempt_at: core.last_attempt_at,
                last_error: None,
                outcome,
                retired_at: now,
            })
        })
    }

    /// Atomically moves all `settled` receipts in `(system, scope_key)` into
    /// retired history while preserving every `pending` intent in that scope
    /// untouched.
    pub fn retire_scope(
        &mut self,
        system: &str,
        scope_key: &str,
        now: Timestamp,
    ) -> Result<ScopeRetirement, EffectIntentError> {
        let system = validate_token("system", system, MAX_IDENTIFIER_LEN)?;
        let scope_key = validate_token("scope_key", scope_key, MAX_IDENTIFIER_LEN)?;
        let path = self.db.path().to_path_buf();
        let now_str = now.to_string();
        let now_ms = now.as_millisecond();
        self.db.write(|tx| {
            tx.execute(
                "INSERT INTO external_effect_history (
                    system, target, kind, idempotency_key,
                    reconciliation_marker, target_surface, scope_key, metadata,
                    attempt_count, created_at, last_attempt_at, last_error,
                    outcome, settlement_source, external_id, receipt_metadata,
                    settled_at, cancel_reason, retired_at, retired_at_ms
                 )
                 SELECT
                    system, target, kind, idempotency_key,
                    reconciliation_marker, target_surface, scope_key, metadata,
                    attempt_count, created_at, last_attempt_at, NULL,
                    'settled', settlement_source, external_id, receipt_metadata,
                    settled_at, NULL, ?3, ?4
                 FROM external_effect_intents
                 WHERE system = ?1 AND scope_key = ?2 AND state = 'settled'
                 ORDER BY settled_at ASC, target ASC, kind ASC, idempotency_key ASC",
                params![system, scope_key, now_str, now_ms],
            )
            .map_err(sqlite_err(&path))?;
            let retired_settled = tx
                .execute(
                    "DELETE FROM external_effect_intents
                     WHERE system = ?1 AND scope_key = ?2 AND state = 'settled'",
                    params![system, scope_key],
                )
                .map_err(sqlite_err(&path))?;
            let kept_pending_raw: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM external_effect_intents
                     WHERE system = ?1 AND scope_key = ?2 AND state = 'pending'",
                    params![system, scope_key],
                    |row| row.get(0),
                )
                .map_err(sqlite_err(&path))?;
            let kept_pending = usize::try_from(kept_pending_raw).map_err(|_| {
                EffectIntentError::CorruptRecord(format!(
                    "invalid pending count `{kept_pending_raw}`"
                ))
            })?;
            Ok(ScopeRetirement {
                retired_settled,
                kept_pending,
            })
        })
    }

    /// Deletes at most `limit` retired history entries whose retirement
    /// timestamp is at or before `retired_before`, ordered oldest first.
    /// Never reads or modifies active `pending` or `settled` rows.
    pub fn prune_history(
        &mut self,
        retired_before: Timestamp,
        limit: usize,
    ) -> Result<usize, EffectIntentError> {
        if limit == 0 {
            return Ok(0);
        }
        let path = self.db.path().to_path_buf();
        let cutoff_ms = retired_before.as_millisecond();
        let limit_sql = i64::try_from(limit).unwrap_or(i64::MAX);
        self.db.write(|tx| {
            tx.execute(
                "DELETE FROM external_effect_history
                 WHERE id IN (
                     SELECT id FROM external_effect_history
                     WHERE retired_at_ms <= ?1
                     ORDER BY retired_at_ms ASC, id ASC
                     LIMIT ?2
                 )",
                params![cutoff_ms, limit_sql],
            )
            .map_err(sqlite_err(&path))
        })
    }
}

/// Lock-free lookup of one active external-effect intent by key.
/// Returns `Ok(None)` when the store file does not exist yet or the key is not
/// active, creating no files or sidecars.
pub fn get(home: &Home, key: &EffectKey) -> Result<Option<EffectIntent>, EffectIntentError> {
    let descriptor = store(home);
    let Some(conn) = descriptor.read(home.opening().store_access())? else {
        return Ok(None);
    };
    load_active(&conn, &descriptor.file, key)
}

/// Lock-free listing of active unsettled (`pending`) intents matching `filter`.
/// Returns an empty vector when the store file does not exist yet.
pub fn list_pending(
    home: &Home,
    filter: &PendingFilter<'_>,
) -> Result<Vec<PendingIntent>, EffectIntentError> {
    for (field, value) in [
        ("system", filter.system),
        ("target", filter.target),
        ("kind", filter.kind),
        ("scope_key", filter.scope_key),
    ] {
        if let Some(value) = value {
            validate_token(field, value, MAX_IDENTIFIER_LEN)?;
        }
    }
    let descriptor = store(home);
    let Some(conn) = descriptor.read(home.opening().store_access())? else {
        return Ok(Vec::new());
    };
    let query = format!(
        "SELECT {ACTIVE_COLUMNS} FROM external_effect_intents
         WHERE state = 'pending'
           AND (?1 IS NULL OR system = ?1)
           AND (?2 IS NULL OR target = ?2)
           AND (?3 IS NULL OR kind = ?3)
           AND (?4 IS NULL OR scope_key = ?4)
         ORDER BY created_at ASC, system ASC, target ASC, kind ASC, idempotency_key ASC"
    );
    let mut stmt = conn.prepare(&query).map_err(sqlite_err(&descriptor.file))?;
    let rows = stmt
        .query_map(
            params![filter.system, filter.target, filter.kind, filter.scope_key],
            RawActiveRow::from_row,
        )
        .map_err(sqlite_err(&descriptor.file))?;

    let mut out = Vec::new();
    for row in rows {
        match row.map_err(sqlite_err(&descriptor.file))?.into_domain()? {
            EffectIntent::Pending(pending) => out.push(pending),
            EffectIntent::Settled(settled) => {
                return Err(EffectIntentError::CorruptRecord(format!(
                    "pending query returned settled intent {}",
                    settled.key
                )));
            }
        }
    }
    Ok(out)
}

/// Lock-free listing of all active intents (`pending` and `settled`) belonging
/// to `(system, scope_key)`. Returns an empty vector when the store file does
/// not exist yet.
pub fn list_by_scope(
    home: &Home,
    system: &str,
    scope_key: &str,
) -> Result<Vec<EffectIntent>, EffectIntentError> {
    let system = validate_token("system", system, MAX_IDENTIFIER_LEN)?;
    let scope_key = validate_token("scope_key", scope_key, MAX_IDENTIFIER_LEN)?;

    let descriptor = store(home);
    let Some(conn) = descriptor.read(home.opening().store_access())? else {
        return Ok(Vec::new());
    };
    let query = format!(
        "SELECT {ACTIVE_COLUMNS} FROM external_effect_intents
         WHERE system = ?1 AND scope_key = ?2
         ORDER BY created_at ASC, target ASC, kind ASC, idempotency_key ASC"
    );
    let mut stmt = conn.prepare(&query).map_err(sqlite_err(&descriptor.file))?;
    let rows = stmt
        .query_map(params![system, scope_key], RawActiveRow::from_row)
        .map_err(sqlite_err(&descriptor.file))?;

    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(sqlite_err(&descriptor.file))?.into_domain()?);
    }
    Ok(out)
}

/// Lock-free listing of retired external-effect history matching `filter`,
/// ordered oldest retirement first. Returns an empty vector when the store file
/// does not exist yet.
pub fn list_history(
    home: &Home,
    filter: &HistoryFilter<'_>,
) -> Result<Vec<RetiredIntent>, EffectIntentError> {
    for (field, value) in [
        ("system", filter.system),
        ("target", filter.target),
        ("kind", filter.kind),
        ("idempotency_key", filter.idempotency_key),
        ("scope_key", filter.scope_key),
    ] {
        if let Some(value) = value {
            validate_token(field, value, MAX_IDENTIFIER_LEN)?;
        }
    }
    let descriptor = store(home);
    let Some(conn) = descriptor.read(home.opening().store_access())? else {
        return Ok(Vec::new());
    };
    if filter.limit == Some(0) {
        return Ok(Vec::new());
    }
    let limit_sql = filter
        .limit
        .map(|n| i64::try_from(n).unwrap_or(i64::MAX))
        .unwrap_or(-1);
    let query = format!(
        "SELECT {HISTORY_COLUMNS} FROM external_effect_history
         WHERE (?1 IS NULL OR system = ?1)
           AND (?2 IS NULL OR target = ?2)
           AND (?3 IS NULL OR kind = ?3)
           AND (?4 IS NULL OR idempotency_key = ?4)
           AND (?5 IS NULL OR scope_key = ?5)
         ORDER BY retired_at_ms ASC, id ASC
         LIMIT ?6"
    );
    let mut stmt = conn.prepare(&query).map_err(sqlite_err(&descriptor.file))?;
    let rows = stmt
        .query_map(
            params![
                filter.system,
                filter.target,
                filter.kind,
                filter.idempotency_key,
                filter.scope_key,
                limit_sql,
            ],
            RawHistoryRow::from_row,
        )
        .map_err(sqlite_err(&descriptor.file))?;

    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(sqlite_err(&descriptor.file))?.into_domain()?);
    }
    Ok(out)
}
