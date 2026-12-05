//! Write-isolated SQLite store and lock-free read surface for the
//! external-effect intent home (`state/effect-intents.db` under
//! `state/effect-intents.lock`).

use std::path::Path;
use std::time::{Duration, Instant};

use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::{self, Connection, OptionalExtension, params};
use instrukt_core::state_db::{Schema, Store, StoreDb, StoreError, StoreLock};
use jiff::{SignedDuration, Timestamp};

use super::_codec::{
    ACTIVE_COLUMNS, DecodedCore, HISTORY_COLUMNS, RawActiveRow, RawHistoryRow, insert_history_row,
};
use super::_model::{MAX_IDENTIFIER_LEN, MAX_TEXT_LEN, validate_text, validate_token};
use super::{
    BeginOutcome, EffectIntent, EffectIntentError, EffectKey, HistoryFilter, NewEffectIntent,
    PendingFilter, PendingIntent, RetiredIntent, RetiredOutcome, ScopeRetirement, SettledIntent,
    Settlement,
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

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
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

fn delete_active(
    tx: &rusqlite::Transaction<'_>,
    path: &Path,
    key: &EffectKey,
    expected_state: &str,
) -> Result<(), EffectIntentError> {
    tx.execute(
        "DELETE FROM external_effect_intents
         WHERE system = ?1 AND target = ?2 AND kind = ?3 AND idempotency_key = ?4
           AND state = ?5",
        params![
            key.system(),
            key.target(),
            key.kind(),
            key.idempotency_key(),
            expected_state,
        ],
    )
    .map_err(sqlite_err(path))?;
    Ok(())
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
    fn write_tx<T>(
        &mut self,
        change: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, EffectIntentError>,
    ) -> Result<T, EffectIntentError> {
        self.db.write(change)
    }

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
        let started = Instant::now();
        let path = self.db.path().to_path_buf();
        let outcome = self.write_tx(|tx| {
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
        })?;
        let duration_ms = elapsed_ms(started);
        match &outcome {
            BeginOutcome::Recorded(p) => tracing::debug!(
                event = "effect_intent_recorded",
                system = p.key.system(),
                target = p.key.target(),
                kind = p.key.kind(),
                idempotency_key = p.key.idempotency_key(),
                target_surface = p.target_surface.as_str(),
                attempt_count = p.attempt_count,
                duration_ms,
            ),
            BeginOutcome::AlreadyPending(p) => tracing::debug!(
                event = "effect_intent_already_pending",
                system = p.key.system(),
                target = p.key.target(),
                kind = p.key.kind(),
                idempotency_key = p.key.idempotency_key(),
                target_surface = p.target_surface.as_str(),
                attempt_count = p.attempt_count,
                duration_ms,
            ),
            BeginOutcome::AlreadySettled(s) => tracing::debug!(
                event = "effect_intent_already_settled",
                system = s.key.system(),
                target = s.key.target(),
                kind = s.key.kind(),
                idempotency_key = s.key.idempotency_key(),
                source = s.source.as_str(),
                duration_ms,
            ),
        }
        Ok(outcome)
    }

    /// Records a confirmed retry attempt on an active `pending` intent:
    /// increments `attempt_count`, updates `last_attempt_at`, and clears
    /// `last_error`.
    pub fn record_retry(
        &mut self,
        key: &EffectKey,
        now: Timestamp,
    ) -> Result<PendingIntent, EffectIntentError> {
        let started = Instant::now();
        let path = self.db.path().to_path_buf();
        let pending = self.write_tx(|tx| {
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
        })?;
        tracing::warn!(
            event = "effect_intent_retried",
            system = pending.key.system(),
            target = pending.key.target(),
            kind = pending.key.kind(),
            idempotency_key = pending.key.idempotency_key(),
            attempt_count = pending.attempt_count,
            duration_ms = elapsed_ms(started),
        );
        Ok(pending)
    }

    /// Records a transient lookup or external call failure summary on an active
    /// `pending` intent, leaving it unsettled for a subsequent recovery pass.
    pub fn record_failure(
        &mut self,
        key: &EffectKey,
        reason: &str,
        now: Timestamp,
    ) -> Result<PendingIntent, EffectIntentError> {
        let started = Instant::now();
        let reason = validate_text("reason", reason, MAX_TEXT_LEN)?;
        let path = self.db.path().to_path_buf();
        let pending = self.write_tx(|tx| {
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
        })?;
        tracing::warn!(
            event = "effect_intent_attempt_failed",
            system = pending.key.system(),
            target = pending.key.target(),
            kind = pending.key.kind(),
            idempotency_key = pending.key.idempotency_key(),
            attempt_count = pending.attempt_count,
            duration_ms = elapsed_ms(started),
        );
        Ok(pending)
    }

    /// Transitions an active `pending` intent to `settled` with direct or
    /// reconciled provenance. Refuses missing or already-settled intents.
    pub fn settle(
        &mut self,
        key: &EffectKey,
        settlement: &Settlement,
        now: Timestamp,
    ) -> Result<SettledIntent, EffectIntentError> {
        let started = Instant::now();
        let path = self.db.path().to_path_buf();
        let settled = self.write_tx(|tx| {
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
        })?;
        tracing::debug!(
            event = "effect_intent_settled",
            system = settled.key.system(),
            target = settled.key.target(),
            kind = settled.key.kind(),
            idempotency_key = settled.key.idempotency_key(),
            source = settled.source.as_str(),
            external_id = settled.external_id.as_deref(),
            duration_ms = elapsed_ms(started),
        );
        Ok(settled)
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
        let started = Instant::now();
        let reason = validate_text("reason", reason, MAX_TEXT_LEN)?;
        let path = self.db.path().to_path_buf();
        let retired = self.write_tx(|tx| {
            let pending = expect_pending(tx, &path, key)?;
            delete_active(tx, &path, key, "pending")?;
            let core = DecodedCore::from_pending(pending);
            let outcome = RetiredOutcome::Cancelled { reason };
            let id = insert_history_row(tx, &core, &outcome, now, sqlite_err(&path))?;
            Ok(core.into_retired(id, outcome, now))
        })?;
        tracing::debug!(
            event = "effect_intent_cancelled",
            system = retired.key.system(),
            target = retired.key.target(),
            kind = retired.key.kind(),
            idempotency_key = retired.key.idempotency_key(),
            duration_ms = elapsed_ms(started),
        );
        Ok(retired)
    }

    /// Atomically moves a single active `settled` receipt into retired history.
    /// Refuses missing intents (`NotFound`) and active `pending` intents
    /// (`StillPending`).
    pub fn retire(
        &mut self,
        key: &EffectKey,
        now: Timestamp,
    ) -> Result<RetiredIntent, EffectIntentError> {
        let started = Instant::now();
        let path = self.db.path().to_path_buf();
        let retired = self.write_tx(|tx| {
            let settled = match load_active(tx, &path, key)? {
                None => return Err(EffectIntentError::NotFound { key: key.clone() }),
                Some(EffectIntent::Pending(_)) => {
                    return Err(EffectIntentError::StillPending { key: key.clone() });
                }
                Some(EffectIntent::Settled(settled)) => settled,
            };
            delete_active(tx, &path, key, "settled")?;
            let outcome = RetiredOutcome::Settled {
                source: settled.source,
                external_id: settled.external_id.clone(),
                receipt_metadata: settled.receipt_metadata.clone(),
                settled_at: settled.settled_at,
            };
            let core = DecodedCore::from_settled(settled);
            let id = insert_history_row(tx, &core, &outcome, now, sqlite_err(&path))?;
            Ok(core.into_retired(id, outcome, now))
        })?;
        tracing::debug!(
            event = "effect_intent_retired",
            system = retired.key.system(),
            target = retired.key.target(),
            kind = retired.key.kind(),
            idempotency_key = retired.key.idempotency_key(),
            duration_ms = elapsed_ms(started),
        );
        Ok(retired)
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
        let started = Instant::now();
        let system = validate_token("system", system, MAX_IDENTIFIER_LEN)?;
        let scope_key = validate_token("scope_key", scope_key, MAX_IDENTIFIER_LEN)?;
        let path = self.db.path().to_path_buf();
        let now_str = now.to_string();
        let now_ms = now.as_millisecond();
        let summary = self.write_tx(|tx| {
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
        })?;
        tracing::debug!(
            event = "effect_intent_scope_retired",
            system = system.as_str(),
            scope_key = scope_key.as_str(),
            retired_settled = summary.retired_settled,
            kept_pending = summary.kept_pending,
            duration_ms = elapsed_ms(started),
        );
        Ok(summary)
    }

    /// Deletes at most `limit` retired history entries whose retirement
    /// timestamp is at or before `retired_before`, ordered oldest first.
    /// Never reads or modifies active `pending` or `settled` rows.
    pub fn prune_history(
        &mut self,
        retired_before: Timestamp,
        limit: usize,
    ) -> Result<usize, EffectIntentError> {
        let started = Instant::now();
        let pruned = if limit == 0 {
            0
        } else {
            let path = self.db.path().to_path_buf();
            let cutoff_ms = retired_before.as_millisecond();
            let limit_sql = i64::try_from(limit).unwrap_or(i64::MAX);
            self.write_tx(|tx| {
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
            })?
        };
        tracing::debug!(
            event = "effect_intent_history_pruned",
            pruned,
            limit,
            duration_ms = elapsed_ms(started),
        );
        Ok(pruned)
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
