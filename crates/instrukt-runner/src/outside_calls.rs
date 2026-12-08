//! Runner-owned outside-call count contract, persistence, standing query, and
//! nearing-allowance anomaly notification (`project/instrukt/spec/domain/runner`,
//! Outside call count; `project/instrukt/design/architecture/outside-gate`,
//! Counting calls).

use std::collections::BTreeMap;

use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::{Home, Opening};
use instrukt_core::interfaces::{
    AllowanceStanding, OutsideCallerCount, OutsideCallsReport, OutsideCallsStanding,
    OutsideCallsStandingError, OutsideServiceStanding,
};
use instrukt_core::state_db::rusqlite::params;
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};
use instrukt_outside::http::redact_url;
use instrukt_outside::{MeterSnapshot, format_hour_utc};
use jiff::{SignedDuration, Timestamp};

/// Retention horizon for hourly outside-call buckets and ended allowance marks.
const RETENTION_WINDOW: SignedDuration = SignedDuration::from_hours(7 * 24);

/// Maximum top spenders included in a single allowance-anomaly notification reference.
const ANOMALY_TOP_SPENDERS_LIMIT: usize = 5;

/// Allowance window duration assumed when summing window spenders ending at `reset_at`.
const ALLOWANCE_WINDOW: SignedDuration = SignedDuration::from_hours(1);

/// Whether an [`octocrab::Error`] indicates the request could have reached the
/// wire rather than failing while building the request, authenticating locally,
/// or opening the transport connection.
pub fn octocrab_error_reached_wire(error: &octocrab::Error) -> bool {
    match error {
        octocrab::Error::JWT { .. }
        | octocrab::Error::UriParse { .. }
        | octocrab::Error::Uri { .. }
        | octocrab::Error::Installation { .. }
        | octocrab::Error::InstallationTokenInvalidAuth { .. }
        | octocrab::Error::InvalidHeaderValue { .. }
        | octocrab::Error::Http { .. }
        | octocrab::Error::Encoder { .. } => false,
        octocrab::Error::Reqwest { source, .. } => {
            instrukt_outside::http::reqwest_error_reached_wire(source)
        }
        octocrab::Error::Service { source, .. } => {
            instrukt_outside::http::error_chain_reached_wire(source.as_ref())
        }
        _ => true,
    }
}

/// Hands a drained [`MeterSnapshot`] over to this home's authoritative
/// `state/instrukt.db` in one short `state/writer.lock` transaction, pruning
/// buckets and ended allowance marks older than [`RETENTION_WINDOW`].
///
/// Honors `outside-gate`'s invariant ("Counting never holds a call"): on any
/// database, lock, or behind-schema failure, logs a structured warning with
/// path and cause and drops the batch without failing the caller.
pub fn record_handover(home: &Home, snapshot: MeterSnapshot, now: Timestamp) {
    if snapshot.is_empty() {
        return;
    }
    if let Err(error) = try_record_handover(home, &snapshot, now) {
        tracing::warn!(
            event = "outside_calls_handover_dropped",
            path = %home.state_db_file().display(),
            buckets = snapshot.counts.len(),
            allowances = snapshot.allowances.len(),
            error = %error,
            "dropping outside-call count batch because state database could not accept it"
        );
    }
}

fn try_record_handover(
    home: &Home,
    snapshot: &MeterSnapshot,
    now: Timestamp,
) -> Result<(), StateDbError> {
    let mut db = StateDb::open(home)?;
    let tx = db.transaction()?;
    let path = home.state_db_file();
    let sql = |source| StateDbError::Sqlite {
        path: path.clone(),
        source,
    };

    if !snapshot.counts.is_empty() {
        let mut stmt = tx
            .prepare(
                "INSERT INTO outside_call_counts
                     (hour_utc, service, scope, resource, caller, charged, count)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (hour_utc, service, scope, resource, caller, charged)
                 DO UPDATE SET count = count + excluded.count",
            )
            .map_err(sql)?;
        for bucket in &snapshot.counts {
            let charged: i64 = i64::from(bucket.charged);
            let count = i64::try_from(bucket.count).unwrap_or(i64::MAX);
            stmt.execute(params![
                bucket.hour_utc,
                bucket.service,
                bucket.scope,
                bucket.resource,
                bucket.caller,
                charged,
                count,
            ])
            .map_err(sql)?;
        }
    }

    if !snapshot.allowances.is_empty() {
        let mut stmt = tx
            .prepare(
                "INSERT INTO outside_allowance_marks
                     (service, scope, resource, reset_at, limit_total, remaining, trigger_caller, marked_at, notified_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)
                 ON CONFLICT (service, scope, resource, reset_at)
                 DO UPDATE SET
                     limit_total = excluded.limit_total,
                     remaining = CASE
                         WHEN excluded.remaining < outside_allowance_marks.remaining
                         THEN excluded.remaining
                         ELSE outside_allowance_marks.remaining
                     END,
                     trigger_caller = CASE
                         WHEN excluded.remaining < outside_allowance_marks.remaining
                         THEN excluded.trigger_caller
                         ELSE outside_allowance_marks.trigger_caller
                     END,
                     marked_at = CASE
                         WHEN excluded.remaining < outside_allowance_marks.remaining
                         THEN excluded.marked_at
                         ELSE outside_allowance_marks.marked_at
                     END",
            )
            .map_err(sql)?;
        for mark in &snapshot.allowances {
            let limit_total = i64::try_from(mark.limit_total).unwrap_or(i64::MAX);
            let remaining = i64::try_from(mark.remaining).unwrap_or(i64::MAX);
            stmt.execute(params![
                mark.service,
                mark.scope,
                mark.resource,
                mark.reset_at,
                limit_total,
                remaining,
                mark.trigger_caller,
                mark.marked_at,
            ])
            .map_err(sql)?;
        }
    }

    let cutoff_ts = now - RETENTION_WINDOW;
    let cutoff_hour = format_hour_utc(cutoff_ts);
    let cutoff_reset = cutoff_ts.to_string();
    tx.execute(
        "DELETE FROM outside_call_counts WHERE hour_utc < ?1",
        params![cutoff_hour],
    )
    .map_err(sql)?;
    tx.execute(
        "DELETE FROM outside_allowance_marks WHERE reset_at < ?1",
        params![cutoff_reset],
    )
    .map_err(sql)?;

    tx.commit().map_err(sql)?;
    Ok(())
}

/// Checks for active unnotified nearing-end allowance marks on runner wake,
/// notifies through `runner.notify` once per `(service, scope, resource, reset_at)`
/// window, and stamps `notified_at` so the same window is never notified twice.
pub fn notify_nearing_allowances(home: &Home, config: &Configuration, env: &Env, now: Timestamp) {
    let pending = match load_unnotified_allowances(home, now) {
        Ok(pending) => pending,
        Err(error) => {
            tracing::warn!(
                event = "outside_allowance_check_failed",
                path = %home.state_db_file().display(),
                error = %error,
            );
            return;
        }
    };
    if pending.is_empty() {
        return;
    }

    for item in &pending {
        let reference = format_anomaly_reference(item);
        crate::anomaly::notify(config, env, &reference, None);
    }

    if let Err(error) = mark_allowances_notified(home, &pending, now) {
        tracing::warn!(
            event = "outside_allowance_mark_notified_failed",
            path = %home.state_db_file().display(),
            error = %error,
        );
    }
}

struct PendingAllowanceNotification {
    service: String,
    scope: String,
    resource: String,
    reset_at: String,
    limit_total: u64,
    remaining: u64,
    trigger_caller: String,
    top_spenders: Vec<(String, u64)>,
}

fn load_unnotified_allowances(
    home: &Home,
    now: Timestamp,
) -> Result<Vec<PendingAllowanceNotification>, StateDbError> {
    let Some(read) = StateRead::open(&home.opened(Opening::Diagnostic))? else {
        return Ok(Vec::new());
    };
    let path = read.path().to_path_buf();
    let sql = |source| StateDbError::Sqlite {
        path: path.clone(),
        source,
    };
    let now_str = now.to_string();
    let mut stmt = read
        .conn()
        .prepare(
            "SELECT service, scope, resource, reset_at, limit_total, remaining, trigger_caller
             FROM outside_allowance_marks
             WHERE notified_at IS NULL AND reset_at > ?1
             ORDER BY service, scope, resource, reset_at",
        )
        .map_err(sql)?;
    let rows = stmt
        .query_map(params![now_str], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
            ))
        })
        .map_err(sql)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql)?;

    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let mut top_stmt = read
        .conn()
        .prepare(
            "SELECT caller, SUM(count) AS total
             FROM outside_call_counts
             WHERE service = ?1
               AND scope = ?2
               AND resource = ?3
               AND hour_utc >= ?4
               AND hour_utc <= ?5
               AND charged = 1
             GROUP BY caller
             ORDER BY total DESC, caller ASC
             LIMIT ?6",
        )
        .map_err(sql)?;

    let mut out = Vec::with_capacity(rows.len());
    for (service, scope, resource, reset_at, limit_total, remaining, trigger_caller) in rows {
        // Sum callers across the allowance's window ending at `reset_at` (which
        // normally spans two UTC clock-hour buckets), falling back to `now`'s
        // window only if `reset_at` cannot be parsed.
        let window_end = reset_at.parse::<Timestamp>().unwrap_or(now);
        let window_start = window_end
            .checked_sub(ALLOWANCE_WINDOW)
            .unwrap_or(window_end);
        let start_hour = format_hour_utc(window_start);
        let end_hour = format_hour_utc(window_end);
        let top_spenders = top_stmt
            .query_map(
                params![
                    service,
                    scope,
                    resource,
                    start_hour,
                    end_hour,
                    ANOMALY_TOP_SPENDERS_LIMIT as i64
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                    ))
                },
            )
            .map_err(sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql)?;
        out.push(PendingAllowanceNotification {
            service,
            scope,
            resource,
            reset_at,
            limit_total: u64::try_from(limit_total).unwrap_or(0),
            remaining: u64::try_from(remaining).unwrap_or(0),
            trigger_caller,
            top_spenders,
        });
    }
    Ok(out)
}

fn mark_allowances_notified(
    home: &Home,
    items: &[PendingAllowanceNotification],
    now: Timestamp,
) -> Result<(), StateDbError> {
    let mut db = StateDb::open(home)?;
    let tx = db.transaction()?;
    let path = home.state_db_file();
    let sql = |source| StateDbError::Sqlite {
        path: path.clone(),
        source,
    };
    let now_str = now.to_string();
    {
        let mut stmt = tx
            .prepare(
                "UPDATE outside_allowance_marks
                 SET notified_at = ?1
                 WHERE service = ?2
                   AND scope = ?3
                   AND resource = ?4
                   AND reset_at = ?5
                   AND notified_at IS NULL",
            )
            .map_err(sql)?;
        for item in items {
            stmt.execute(params![
                now_str,
                item.service,
                item.scope,
                item.resource,
                item.reset_at,
            ])
            .map_err(sql)?;
        }
    }
    tx.commit().map_err(sql)?;
    Ok(())
}

fn safe_scope(scope: &str) -> String {
    if scope.starts_with("http://") || scope.starts_with("https://") {
        redact_url(scope).trim_end_matches('/').to_owned()
    } else {
        scope.to_owned()
    }
}

fn format_anomaly_reference(item: &PendingAllowanceNotification) -> String {
    let scope = safe_scope(&item.scope);
    let resource = if item.resource.is_empty() {
        String::new()
    } else {
        format!("/{}", item.resource)
    };
    let spenders = if item.top_spenders.is_empty() {
        String::new()
    } else {
        let joined: Vec<String> = item
            .top_spenders
            .iter()
            .map(|(caller, count)| format!("{caller}={count}"))
            .collect();
        format!(" top=[{}]", joined.join(","))
    };
    format!(
        "outside-allowance:{}:{scope}{resource} remaining={}/{} trigger={} reset={}{spenders}",
        item.service, item.remaining, item.limit_total, item.trigger_caller, item.reset_at,
    )
}

/// Runner's local-only, lock-free [`OutsideCallsStanding`] implementation,
/// wired into `publication::status` by `instrukt-cli`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Standing;

impl OutsideCallsStanding for Standing {
    fn standing(
        &self,
        home: &Home,
        now: Timestamp,
    ) -> Result<OutsideCallsReport, OutsideCallsStandingError> {
        let diag = home.opened(Opening::Diagnostic);
        let read = match StateRead::open(&diag) {
            Ok(Some(read)) => read,
            Ok(None) => return Ok(OutsideCallsReport::default()),
            // Schema version mismatches are already surfaced on `machine.state_database`
            // without failing `instrukt status`.
            Err(
                StateDbError::Older { .. }
                | StateDbError::Behind { .. }
                | StateDbError::Newer { .. },
            ) => return Ok(OutsideCallsReport::default()),
            Err(error) => {
                return Err(OutsideCallsStandingError {
                    path: diag.state_db_file(),
                    reason: error.to_string(),
                });
            }
        };

        let path = read.path().to_path_buf();
        let map_sql = |error: instrukt_core::state_db::rusqlite::Error| OutsideCallsStandingError {
            path: path.clone(),
            reason: error.to_string(),
        };

        let current_hour = format_hour_utc(now);
        let day_cutoff = format_hour_utc(now - SignedDuration::from_hours(23));

        let mut counts_stmt = read
            .conn()
            .prepare(
                "SELECT service, scope, caller, hour_utc, charged, count
                 FROM outside_call_counts
                 WHERE hour_utc >= ?1 AND hour_utc <= ?2",
            )
            .map_err(map_sql)?;

        let mut services_map: BTreeMap<(String, String), ServiceAccumulator> = BTreeMap::new();
        let rows = counts_stmt
            .query_map(params![day_cutoff, current_hour], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)? != 0,
                    u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
                ))
            })
            .map_err(map_sql)?;

        for row in rows {
            let (service, scope, caller, hour_utc, charged, count) = row.map_err(map_sql)?;
            let entry = services_map
                .entry((service, safe_scope(&scope)))
                .or_default();
            let in_last_hour = hour_utc == current_hour;
            if charged {
                entry.last_24h_charged = entry.last_24h_charged.saturating_add(count);
                if in_last_hour {
                    entry.last_hour_charged = entry.last_hour_charged.saturating_add(count);
                }
            } else {
                entry.last_24h_uncharged = entry.last_24h_uncharged.saturating_add(count);
                if in_last_hour {
                    entry.last_hour_uncharged = entry.last_hour_uncharged.saturating_add(count);
                }
            }
            let caller_totals = entry.callers.entry(caller).or_default();
            if charged {
                caller_totals.0 = caller_totals.0.saturating_add(count);
            } else {
                caller_totals.1 = caller_totals.1.saturating_add(count);
            }
        }

        let services = services_map
            .into_iter()
            .map(|((service, scope), acc)| {
                let mut callers: Vec<OutsideCallerCount> = acc
                    .callers
                    .into_iter()
                    .map(|(caller, (charged, uncharged))| OutsideCallerCount {
                        caller,
                        charged,
                        uncharged,
                    })
                    .collect();
                callers.sort_by(|a, b| {
                    b.charged
                        .cmp(&a.charged)
                        .then_with(|| b.uncharged.cmp(&a.uncharged))
                        .then_with(|| a.caller.cmp(&b.caller))
                });
                OutsideServiceStanding {
                    service,
                    scope,
                    last_hour_charged: acc.last_hour_charged,
                    last_hour_uncharged: acc.last_hour_uncharged,
                    last_24h_charged: acc.last_24h_charged,
                    last_24h_uncharged: acc.last_24h_uncharged,
                    top_callers: callers,
                }
            })
            .collect();

        let now_str = now.to_string();
        let mut marks_stmt = read
            .conn()
            .prepare(
                "SELECT service, scope, resource, reset_at, limit_total, remaining, trigger_caller, marked_at, notified_at
                 FROM outside_allowance_marks
                 WHERE reset_at > ?1
                 ORDER BY service, scope, resource, reset_at",
            )
            .map_err(map_sql)?;
        let nearing_allowances = marks_stmt
            .query_map(params![now_str], |row| {
                Ok(AllowanceStanding {
                    service: row.get(0)?,
                    scope: safe_scope(&row.get::<_, String>(1)?),
                    resource: row.get(2)?,
                    reset_at: row.get(3)?,
                    limit_total: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
                    remaining: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
                    trigger_caller: row.get(6)?,
                    marked_at: row.get(7)?,
                    notified_at: row.get(8)?,
                })
            })
            .map_err(map_sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_sql)?;

        Ok(OutsideCallsReport {
            services,
            nearing_allowances,
        })
    }
}

#[derive(Default)]
struct ServiceAccumulator {
    last_hour_charged: u64,
    last_hour_uncharged: u64,
    last_24h_charged: u64,
    last_24h_uncharged: u64,
    callers: BTreeMap<String, (u64, u64)>,
}
