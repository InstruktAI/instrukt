//! Atomic SQLite cursor, watch-renewal, and alert-episode persistence in
//! `state/instrukt.db` (`company_inbox_cursors`, schema v81), sharing
//! transactions with `events` (`project/instrukt/spec/feature/company/mail-arrival-events`).
//!
//! Stores zero raw mail content, zero sender/subject/filename metadata, and
//! zero credentials.

use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};
use instrukt_runner::event_log;
use instrukt_runner::events::{AppendOutcome, EventEnvelope};
use instrukt_runner::transport::EventScope;
use jiff::Timestamp;

/// Persisted cursor and watch standing for one `(company, inbox)` pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxCursorRecord {
    pub company: ProjectSlug,
    pub inbox: ProjectSlug,
    pub cursor: Option<String>,
    pub cursor_at: Option<Timestamp>,
    pub watch_expiration: Option<Timestamp>,
    pub watch_renewed_at: Option<Timestamp>,
    pub last_push_at: Option<Timestamp>,
    pub delivery_alerted: bool,
    pub auth_alerted: bool,
}

fn parse_opt_ts(raw: Option<String>) -> Option<Timestamp> {
    raw.and_then(|s| s.parse::<Timestamp>().ok())
}

/// Reads the current cursor record for `(company, inbox)` without taking the writer lock.
pub fn load_cursor(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
) -> Result<Option<InboxCursorRecord>, StateDbError> {
    let Some(read) = StateRead::open(home)? else {
        return Ok(None);
    };
    let row = read
        .conn()
        .query_row(
            "SELECT cursor, cursor_at, watch_expiration, watch_renewed_at, last_push_at, delivery_alerted, auth_alerted
             FROM company_inbox_cursors
             WHERE company = ?1 AND inbox = ?2",
            params![company.as_str(), inbox.as_str()],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            },
        )
        .optional()
        .map_err(StateDbError::sqlite(read.path()))?;
    Ok(row.map(
        |(
            cursor,
            cursor_at,
            watch_expiration,
            watch_renewed_at,
            last_push_at,
            delivery_alerted,
            auth_alerted,
        )| InboxCursorRecord {
            company: company.clone(),
            inbox: inbox.clone(),
            cursor,
            cursor_at: parse_opt_ts(cursor_at),
            watch_expiration: parse_opt_ts(watch_expiration),
            watch_renewed_at: parse_opt_ts(watch_renewed_at),
            last_push_at: parse_opt_ts(last_push_at),
            delivery_alerted: delivery_alerted != 0,
            auth_alerted: auth_alerted != 0,
        },
    ))
}

/// Records that a verified push notification was observed for `(company, inbox)`
/// at `now`, clearing any outstanding missing-push delivery alert episode.
pub fn record_push_seen(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    now: Timestamp,
) -> Result<(), StateDbError> {
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    db.write::<_, StateDbError>(|tx| {
        tx.execute(
            "INSERT INTO company_inbox_cursors (company, inbox, last_push_at, delivery_alerted)
             VALUES (?1, ?2, ?3, 0)
             ON CONFLICT(company, inbox) DO UPDATE SET
                 last_push_at = excluded.last_push_at,
                 delivery_alerted = 0",
            params![company.as_str(), inbox.as_str(), now.to_string()],
        )
        .map_err(StateDbError::sqlite(&path))?;
        Ok(())
    })
}

/// Records a successful Gmail `users.watch` registration/renewal.
///
/// If no `cursor` has been stored yet (first activation), initializes `cursor`
/// to `initial_cursor` and clears `auth_alerted`; never overwrites an existing
/// cursor or clears `auth_alerted` while a prior cursor still awaits catch-up
/// commit (leaving `auth_alerted = 0` to `commit_delta_and_events`).
pub fn record_watch_renewed(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    initial_cursor: &str,
    watch_expiration: Timestamp,
    now: Timestamp,
) -> Result<(), StateDbError> {
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    db.write::<_, StateDbError>(|tx| {
        tx.execute(
            "INSERT INTO company_inbox_cursors
                 (company, inbox, cursor, cursor_at, watch_expiration, watch_renewed_at, auth_alerted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?4, 0)
             ON CONFLICT(company, inbox) DO UPDATE SET
                 cursor = COALESCE(company_inbox_cursors.cursor, excluded.cursor),
                 cursor_at = COALESCE(company_inbox_cursors.cursor_at, excluded.cursor_at),
                 watch_expiration = excluded.watch_expiration,
                 watch_renewed_at = excluded.watch_renewed_at,
                 auth_alerted = CASE
                     WHEN company_inbox_cursors.cursor IS NULL THEN 0
                     ELSE company_inbox_cursors.auth_alerted
                 END",
            params![
                company.as_str(),
                inbox.as_str(),
                initial_cursor,
                now.to_string(),
                watch_expiration.to_string()
            ],
        )
        .map_err(StateDbError::sqlite(&path))?;
        Ok(())
    })
}

/// Atomically appends every `company.mail.received` envelope (deduplicated by
/// deterministic occurrence ID) and advances `company_inbox_cursors.cursor` in
/// ONE SQLite transaction, returning the number of newly recorded events.
pub fn commit_delta_and_events(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    new_cursor: &str,
    envelopes: &[EventEnvelope],
    now: Timestamp,
) -> Result<usize, String> {
    let mut db = StateDb::open(home).map_err(|e| format!("cannot open state database: {e}"))?;
    let tx = db
        .transaction()
        .map_err(|e| format!("cannot open state transaction: {e}"))?;
    let mut appended = 0usize;
    for envelope in envelopes {
        match event_log::record_on(&tx, envelope, EventScope::Local, now) {
            Ok(AppendOutcome::Appended) => appended += 1,
            Ok(AppendOutcome::AlreadyLogged) => {}
            Err(err) => {
                return Err(format!("event append failed: {err}"));
            }
        }
    }
    tx.execute(
        "INSERT INTO company_inbox_cursors (company, inbox, cursor, cursor_at, auth_alerted)
         VALUES (?1, ?2, ?3, ?4, 0)
         ON CONFLICT(company, inbox) DO UPDATE SET
             cursor = excluded.cursor,
             cursor_at = excluded.cursor_at,
             auth_alerted = 0",
        params![
            company.as_str(),
            inbox.as_str(),
            new_cursor,
            now.to_string()
        ],
    )
    .map_err(|e| format!("inbox cursor update failed: {e}"))?;
    tx.commit()
        .map_err(|e| format!("atomic inbox cursor commit failed: {e}"))?;
    Ok(appended)
}

/// Atomically marks an alert episode (`auth_alerted` or `delivery_alerted`) and
/// appends one redacted `OperatorAttentionRequested` event if not yet alerted
/// for this episode.
pub fn record_alert_once(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    alert_column: AlertColumn,
    alert_envelope: &EventEnvelope,
    now: Timestamp,
) -> Result<bool, String> {
    let mut db = StateDb::open(home).map_err(|e| format!("cannot open state database: {e}"))?;
    let tx = db
        .transaction()
        .map_err(|e| format!("cannot open alert transaction: {e}"))?;
    let sql_select = match alert_column {
        AlertColumn::Auth => {
            "SELECT auth_alerted FROM company_inbox_cursors WHERE company = ?1 AND inbox = ?2"
        }
        AlertColumn::Delivery => {
            "SELECT delivery_alerted FROM company_inbox_cursors WHERE company = ?1 AND inbox = ?2"
        }
    };
    let already: Option<i64> = tx
        .query_row(sql_select, params![company.as_str(), inbox.as_str()], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| format!("alert query failed: {e}"))?;
    if already.unwrap_or(0) != 0 {
        return Ok(false);
    }
    match event_log::record_on(&tx, alert_envelope, EventScope::Local, now) {
        Ok(AppendOutcome::Appended) | Ok(AppendOutcome::AlreadyLogged) => {}
        Err(err) => return Err(format!("alert append failed: {err}")),
    }
    let sql_upsert = match alert_column {
        AlertColumn::Auth => {
            "INSERT INTO company_inbox_cursors (company, inbox, auth_alerted)
             VALUES (?1, ?2, 1)
             ON CONFLICT(company, inbox) DO UPDATE SET auth_alerted = 1"
        }
        AlertColumn::Delivery => {
            "INSERT INTO company_inbox_cursors (company, inbox, delivery_alerted)
             VALUES (?1, ?2, 1)
             ON CONFLICT(company, inbox) DO UPDATE SET delivery_alerted = 1"
        }
    };
    tx.execute(sql_upsert, params![company.as_str(), inbox.as_str()])
        .map_err(|e| format!("alert flag update failed: {e}"))?;
    tx.commit()
        .map_err(|e| format!("alert commit failed: {e}"))?;
    Ok(true)
}

/// Appends one local event (such as a retry `company.mail.received` or a
/// cursor-recovery `OperatorAttentionRequested`) in a single transaction.
pub fn record_single_event(
    home: &Home,
    envelope: &EventEnvelope,
    now: Timestamp,
) -> Result<AppendOutcome, String> {
    let mut db = StateDb::open(home).map_err(|e| format!("cannot open state database: {e}"))?;
    let tx = db
        .transaction()
        .map_err(|e| format!("cannot open event transaction: {e}"))?;
    let res = event_log::record_on(&tx, envelope, EventScope::Local, now)
        .map_err(|err| format!("event append failed: {err}"))?;
    tx.commit()
        .map_err(|e| format!("event commit failed: {e}"))?;
    Ok(res)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertColumn {
    Auth,
    Delivery,
}
