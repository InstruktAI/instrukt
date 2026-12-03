//! Foreground-owned requests; maintenance only reads this separate WAL unit.
use super::{
    _inspection::{self, Budget, Readiness},
    Extraction, HistoryError, Sources,
};
use instrukt_core::{
    config::Env,
    home::Home,
    state_db::{
        Migration, Schema, Store, StoreDb, StoreLock,
        rusqlite::{Connection, OptionalExtension, params},
    },
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Version 1, then version 2: a terminal receipt stays readable until its
/// holder acknowledges it, while a later request for the same source records a
/// new outstanding receipt.
const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(1),
    create: "CREATE TABLE requests(receipt TEXT PRIMARY KEY,source TEXT NOT NULL UNIQUE);",
    migrations: &[Migration::Sql(
        "CREATE TABLE requests_by_receipt(receipt TEXT PRIMARY KEY,source TEXT NOT NULL);
         INSERT INTO requests_by_receipt SELECT receipt,source FROM requests;
         DROP TABLE requests;
         ALTER TABLE requests_by_receipt RENAME TO requests;
         CREATE INDEX requests_source ON requests(source);",
    )],
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Receipt(String);
impl Receipt {
    pub fn parse(value: &str) -> Result<Self, HistoryError> {
        if value.len() == 32
            && value
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            Ok(Self(value.into()))
        } else {
            Err(HistoryError::InvalidReceipt)
        }
    }
    fn new() -> Result<Self, HistoryError> {
        let reference = instrukt_core::machine::random_hex(16).map_err(|error| {
            HistoryError::Source(format!(
                "secure extraction receipt identity is unavailable: {error}"
            ))
        })?;
        Ok(Self(reference))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for Receipt {
    type Error = HistoryError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}
impl From<Receipt> for String {
    fn from(value: Receipt) -> Self {
        value.0
    }
}
impl std::fmt::Display for Receipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ExtractionStatus {
    Pending,
    Completed {
        #[serde(flatten)]
        report: Extraction,
    },
    Failed {
        detail: String,
    },
}
impl ExtractionStatus {
    pub fn terminal(&self) -> bool {
        !matches!(self, Self::Pending)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionOutcome {
    pub receipt: Receipt,
    pub source: String,
    #[serde(flatten)]
    pub status: ExtractionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_failure: Option<String>,
}

pub(crate) fn store(home: &Home) -> Store {
    Store {
        name: "the history extraction-request store",
        file: home.history_requests_db_file(),
        lock: StoreLock::Exclusive(home.history_requests_lock_file(), Duration::from_secs(2)),
        schema: SCHEMA,
    }
}

pub(super) fn requests(home: &Home) -> Result<Vec<(Receipt, String)>, HistoryError> {
    Ok(_inspection::query(
        home,
        &mut Budget::new(Duration::from_secs(2)),
        Readiness::Requests,
        read_requests,
    )?
    .unwrap_or_default())
}

pub(super) fn inspect(home: &Home) -> Result<Option<Connection>, HistoryError> {
    Ok(store(home).read(instrukt_core::home::StoreAccess::Snapshot)?)
}

fn is_store_refusal(error: &HistoryError) -> bool {
    use instrukt_core::state_db::StoreError;
    matches!(
        error,
        HistoryError::Store(
            StoreError::Behind { .. }
                | StoreError::RollbackPending { .. }
                | StoreError::Newer { .. }
                | StoreError::Older { .. }
                | StoreError::Symlink { .. }
        )
    )
}

fn read_requests(db: &Connection) -> Result<Vec<(Receipt, String)>, HistoryError> {
    let mut statement = db.prepare("SELECT receipt,source FROM requests ORDER BY source")?;
    statement
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .map(|row| {
            let (receipt, source) = row?;
            Ok((Receipt::parse(&receipt)?, source))
        })
        .collect()
}

/// Module admission happens before acquiring the source identity or either store.
pub fn request(
    home: &Home,
    env: &Env,
    sources: &Sources,
) -> Result<ExtractionOutcome, HistoryError> {
    if !super::enabled(home)? {
        return Err(HistoryError::Disabled);
    }
    let source = super::source(home, env, &sources.runtimes)?;
    // Only an outstanding receipt coalesces; a finished one stays its holder's
    // until acknowledged. Unknown outcomes coalesce nothing: a new request is
    // always correct, a finished receipt never is.
    let finished = _inspection::query(
        home,
        &mut Budget::new(Duration::from_secs(2)),
        Readiness::Outcomes,
        |db| {
            let mut statement = db.prepare("SELECT request FROM history_maintenance_outcomes")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<std::collections::BTreeSet<_>, _>>()
                .map_err(HistoryError::from)
        },
    );
    let finished = match finished {
        Ok(Some(receipts)) => Some(receipts),
        Ok(None) | Err(HistoryError::MaintenanceRequired) => Some(Default::default()),
        Err(error) if is_store_refusal(&error) => return Err(error),
        Err(error) => {
            tracing::warn!(event="history_request_outcomes_unavailable",%error);
            None
        }
    };
    let receipt = record_request(
        &mut StoreDb::open(&store(home))?,
        source.identity(),
        finished.as_ref(),
    )?;
    Ok(ExtractionOutcome {
        receipt,
        source: source.identity().to_owned(),
        status: ExtractionStatus::Pending,
        observation_failure: None,
    })
}

/// Coalesces onto the source's outstanding receipt when `finished` is known,
/// else records a new one; it never retires a receipt.
fn record_request(
    db: &mut StoreDb,
    source: &str,
    finished: Option<&std::collections::BTreeSet<String>>,
) -> Result<Receipt, HistoryError> {
    db.write(|tx| -> Result<Receipt, HistoryError> {
        if let Some(finished) = finished {
            let mut statement = tx.prepare("SELECT receipt FROM requests WHERE source=?1")?;
            let outstanding = statement
                .query_map([source], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .find(|receipt| !finished.contains(receipt));
            drop(statement);
            if let Some(receipt) = outstanding {
                return Receipt::parse(&receipt);
            }
        }
        let receipt = Receipt::new()?;
        tx.execute(
            "INSERT INTO requests VALUES(?1,?2)",
            params![receipt.as_str(), source],
        )?;
        Ok(receipt)
    })
}

pub fn extraction(home: &Home, receipt: &Receipt) -> Result<ExtractionOutcome, HistoryError> {
    if !super::enabled(home)? {
        return Err(HistoryError::Disabled);
    }
    let request = requests(home)?.into_iter().find(|(id, _)| id == receipt);
    let outcome = match outcome(home, receipt) {
        Ok(Some(outcome)) => return Ok(outcome),
        Err(error) if is_store_refusal(&error) => return Err(error),
        other => other,
    };
    if let Some((_, source)) = request {
        let observation_failure = match outcome {
            Err(HistoryError::MaintenanceRequired) | Ok(None) => None,
            Err(error) => {
                tracing::warn!(event="history_outcome_unavailable",receipt=%receipt,%error);
                Some(error.public_message().into_owned())
            }
            Ok(Some(_)) => None,
        };
        return Ok(ExtractionOutcome {
            receipt: receipt.clone(),
            source,
            status: ExtractionStatus::Pending,
            observation_failure,
        });
    }
    match outcome {
        Err(error) => Err(error),
        _ => Err(HistoryError::RetiredReceipt),
    }
}

pub fn acknowledge(home: &Home, receipt: &Receipt) -> Result<(), HistoryError> {
    if !super::enabled(home)? {
        return Err(HistoryError::Disabled);
    }
    if !outcome(home, receipt)?.is_some_and(|outcome| outcome.status.terminal()) {
        return Ok(());
    }
    let mut db = StoreDb::open(&store(home))?;
    db.write(|tx| -> Result<(), HistoryError> {
        tx.execute("DELETE FROM requests WHERE receipt=?1", [receipt.as_str()])?;
        Ok(())
    })
}

fn outcome(home: &Home, receipt: &Receipt) -> Result<Option<ExtractionOutcome>, HistoryError> {
    let receipt = receipt.clone();
    Ok(_inspection::query(
        home,
        &mut Budget::new(Duration::from_secs(2)),
        Readiness::Outcomes,
        move |db| stored_outcome(db, &receipt),
    )?
    .flatten())
}

pub(super) fn stored_outcome(
    db: &Connection,
    receipt: &Receipt,
) -> Result<Option<ExtractionOutcome>, HistoryError> {
    db.query_row(
        "SELECT outcome FROM history_maintenance_outcomes WHERE request=?1",
        [receipt.as_str()],
        |row| row.get::<_, String>(0),
    )
    .optional()?
    .map(|json| serde_json::from_str(&json).map_err(HistoryError::from))
    .transpose()
}

pub(super) fn record(
    db: &mut StoreDb,
    requests: &[(Receipt, String)],
    source: &str,
    status: ExtractionStatus,
) -> Result<(), HistoryError> {
    db.write(|tx| -> Result<(), HistoryError> {
        for (receipt, requested_source) in requests.iter().filter(|(_, requested)| requested == source) {
            if stored_outcome(tx, receipt)?.is_some() {
                continue;
            }
            let outcome = ExtractionOutcome {
                receipt: receipt.clone(),
                source: requested_source.clone(),
                status: status.clone(),
                observation_failure:None,
            };
            tx.execute(
                "INSERT INTO history_maintenance_outcomes VALUES(?1,?2) ON CONFLICT(request) DO NOTHING",
                params![receipt.as_str(), serde_json::to_string(&outcome)?],
            )?;
        }
        let retained = requests.iter().map(|(receipt, _)| receipt.as_str()).collect::<Vec<_>>();
        let mut statement = tx.prepare("SELECT request FROM history_maintenance_outcomes")?;
        let orphaned = statement.query_map([], |row| row.get::<_, String>(0))?
            .filter_map(|row| match row {
                Ok(id) if !retained.contains(&id.as_str()) => Some(Ok(id)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            }).collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        for id in orphaned {
            tx.execute("DELETE FROM history_maintenance_outcomes WHERE request=?1", [id])?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn home() -> (tempfile::TempDir, Home) {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        (dir, home)
    }

    #[test]
    fn a_finished_receipt_survives_a_later_request_until_its_holder_acknowledges_it() {
        let (_dir, home) = home();
        let mut db = StoreDb::open(&store(&home)).unwrap();
        let first = record_request(&mut db, "source", Some(&BTreeSet::new())).unwrap();
        assert_eq!(
            record_request(&mut db, "source", Some(&BTreeSet::new())).unwrap(),
            first
        );
        let finished = BTreeSet::from([first.as_str().to_owned()]);
        let second = record_request(&mut db, "source", Some(&finished)).unwrap();
        assert_ne!(second, first);
        let unknown = record_request(&mut db, "source", None).unwrap();
        assert_ne!(unknown, second);
        let held = read_requests(db.conn())
            .unwrap()
            .into_iter()
            .map(|(receipt, _)| receipt)
            .collect::<BTreeSet<_>>();
        assert_eq!(held, BTreeSet::from([first, second, unknown]));
    }

    #[test]
    fn a_version_1_store_keeps_its_receipts_and_admits_a_second_one_per_source() {
        let (_dir, home) = home();
        let earlier = Store {
            schema: Schema {
                migrations: &[],
                ..SCHEMA
            },
            ..store(&home)
        };
        let first = record_request(&mut StoreDb::open(&earlier).unwrap(), "source", None).unwrap();
        assert!(matches!(
            inspect(&home),
            Err(HistoryError::Store(
                instrukt_core::state_db::StoreError::Behind {
                    found: 1,
                    known: 2,
                    ..
                }
            ))
        ));
        assert!(matches!(
            StoreDb::open(&store(&home)),
            Err(instrukt_core::state_db::StoreError::Behind {
                found: 1,
                known: 2,
                ..
            })
        ));
        let mut db = StoreDb::open_migrating(&store(&home)).unwrap();
        let finished = BTreeSet::from([first.as_str().to_owned()]);
        let second = record_request(&mut db, "source", Some(&finished)).unwrap();
        let held = read_requests(db.conn())
            .unwrap()
            .into_iter()
            .collect::<BTreeSet<_>>();
        assert_eq!(
            held,
            BTreeSet::from([(first, "source".to_owned()), (second, "source".to_owned())])
        );
    }
}
