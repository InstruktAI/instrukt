//! Webhook deliveries the reacting computer refused, for `instrukt events
//! status`: per address and reason how many there were and when the latest
//! came. Nothing a sender put in headers or body is kept, and a stranger who
//! tries many addresses cannot grow the record.

use std::collections::BTreeMap;

use instrukt_core::state_db::rusqlite::params;
use jiff::Timestamp;
use serde_json::{Value, json};

use crate::state::{RunnerState, StateError, db_path, sql};

/// The most rows with an address of their own.
const MAX_ROWS: i64 = 200;
/// The longest address with a row of its own; longer ones are counted with the
/// rest.
const MAX_ADDRESS: usize = 200;

/// Why a delivery is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Refusal {
    UnknownHome,
    UndeclaredSource,
    Unauthenticated,
    Malformed,
    TooLarge,
}

impl Refusal {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::UnknownHome => "unknown_home",
            Self::UndeclaredSource => "undeclared_source",
            Self::Unauthenticated => "unauthenticated",
            Self::Malformed => "malformed",
            Self::TooLarge => "too_large",
        }
    }
}

/// One refused delivery.
pub(super) struct Refused {
    pub(super) address: String,
    pub(super) reason: Refusal,
    /// When the queue stored it.
    pub(super) at: Timestamp,
}

/// Adds `refused` in one write. Beyond the bound, rows of addresses no home
/// declares go first, the oldest first, and are counted together in the row
/// without an address.
pub(super) fn record(state: &RunnerState, refused: &[Refused]) -> Result<(), StateError> {
    if refused.is_empty() {
        return Ok(());
    }
    let mut rows = BTreeMap::<(&str, &str), (i64, Timestamp)>::new();
    for Refused {
        address,
        reason,
        at,
    } in refused
    {
        let row = if address.len() > MAX_ADDRESS {
            ("", "")
        } else {
            (address.as_str(), reason.as_str())
        };
        let (count, latest) = rows.entry(row).or_insert((0, *at));
        *count += 1;
        *latest = (*latest).max(*at);
    }
    state.write(|tx| {
        let path = db_path(tx);
        let add = "INSERT INTO webhook_refusals (address, reason, count, latest_at)
                   VALUES (?1, ?2, ?3, ?4)
                   ON CONFLICT (address, reason) DO UPDATE SET
                       count = count + excluded.count,
                       latest_at = max(latest_at, excluded.latest_at)";
        for ((address, reason), (count, latest)) in &rows {
            tx.execute(add, params![address, reason, count, latest.to_string()])
                .map_err(sql(&path))?;
        }
        let surplus = "SELECT rowid FROM webhook_refusals WHERE address != ''
                       ORDER BY reason IN ('unknown_home', 'undeclared_source'), latest_at DESC,
                                address, reason
                       LIMIT -1 OFFSET ?1";
        let (rest, latest): (i64, Option<String>) = tx
            .query_row(
                &format!(
                    "SELECT coalesce(sum(count), 0), max(latest_at) FROM webhook_refusals
                     WHERE rowid IN ({surplus})"
                ),
                params![MAX_ROWS],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(sql(&path))?;
        if let Some(latest) = latest {
            tx.execute(
                &format!("DELETE FROM webhook_refusals WHERE rowid IN ({surplus})"),
                params![MAX_ROWS],
            )
            .map_err(sql(&path))?;
            tx.execute(add, params!["", "", rest, latest])
                .map_err(sql(&path))?;
        }
        Ok(())
    })
}

/// The refusals with an address, the latest first, and the count of the rest.
pub(super) fn read(state: &RunnerState) -> Result<(Vec<Value>, i64), StateError> {
    let rows = state
        .read(|conn, path| {
            conn.prepare(
                "SELECT address, reason, count, latest_at FROM webhook_refusals
                 ORDER BY latest_at DESC, address, reason",
            )
            .map_err(sql(path))?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(sql(path))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql(path))
        })?
        .unwrap_or_default();
    let mut rest = 0;
    let mut refused = Vec::new();
    for (address, reason, count, latest_at) in rows {
        if address.is_empty() {
            rest += count;
        } else {
            refused.push(json!({
                "address": format!("/hooks/inbound/{address}"),
                "reason": reason,
                "count": count,
                "latest_at": latest_at,
            }));
        }
    }
    Ok((refused, rest))
}

#[cfg(test)]
mod tests {
    use super::{MAX_ROWS, Refusal, Refused, read, record};
    use crate::state::RunnerState;
    use instrukt_core::fsx;
    use instrukt_core::home::Home;
    use jiff::{SignedDuration, Timestamp};

    fn refused(address: &str, reason: Refusal, second: i64) -> Refused {
        Refused {
            address: address.to_owned(),
            reason,
            at: Timestamp::UNIX_EPOCH + SignedDuration::from_secs(second),
        }
    }

    #[test]
    fn many_unknown_addresses_neither_grow_the_record_nor_displace_a_declared_one() {
        let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let state = RunnerState::new(&Home::at_user_home(dir.path().to_path_buf()));
        let wrong_secret = |second| refused("project/fork/erp", Refusal::Unauthenticated, second);
        record(&state, &[wrong_secret(0), wrong_secret(1)]).unwrap();
        let mut strangers: Vec<_> = (0..MAX_ROWS + 10)
            .map(|n| {
                let address = format!("company/stranger-{n}/erp");
                refused(&address, Refusal::UnknownHome, 2)
            })
            .collect();
        let long = format!("company/{}/erp", "x".repeat(super::MAX_ADDRESS));
        strangers.push(refused(&long, Refusal::UnknownHome, 2));
        record(&state, &strangers).unwrap();
        record(
            &state,
            &[refused("project/frok/erp", Refusal::UnknownHome, 3)],
        )
        .unwrap();

        let (kept, rest) = read(&state).unwrap();
        assert_eq!(kept.len() as i64, MAX_ROWS);
        // What came last is there to be found, and so is the declared source.
        assert_eq!(kept[0]["address"], "/hooks/inbound/project/frok/erp");
        let declared = kept.last().unwrap();
        assert_eq!(declared["address"], "/hooks/inbound/project/fork/erp");
        assert_eq!(declared["count"], 2);
        assert_eq!(rest, 13);
    }
}
