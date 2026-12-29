//! Which channel is a customer's: `customer_channels` in `state/instrukt.db`
//! (`project/instrukt/spec/feature/work/state-database`).
//!
//! Invariants:
//! - One channel per customer and one customer per channel, held by the table.
//! - A record is written once and never changed; correcting it is forgetting
//!   it and confirming the channel again.
use std::fmt;
use std::str::FromStr;

use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{self, Row, params};
use instrukt_runner::state::{self, RunnerState, StateError};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::ConversationError;

/// A customer as the company's own system identifies it: `<source>:<id>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CustomerRef(String);

/// Text that names no customer of a system.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "expected `<source>:<id>`: the connected service that keeps the customer, in lower case, and the customer's identifier there, such as `erpnext:CUST-0001`"
)]
pub struct InvalidCustomerRef;

impl FromStr for CustomerRef {
    type Err = InvalidCustomerRef;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (source, id) = text.trim().split_once(':').ok_or(InvalidCustomerRef)?;
        let id = id.trim();
        let named = !source.is_empty()
            && source
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'));
        if !named || id.is_empty() || id.chars().any(char::is_control) {
            return Err(InvalidCustomerRef);
        }
        Ok(Self(format!("{source}:{id}")))
    }
}

impl CustomerRef {
    /// The reference as one argument of a shell command.
    pub fn argument(&self) -> String {
        format!("'{}'", self.0.replace('\'', "'\\''"))
    }
}

impl TryFrom<String> for CustomerRef {
    type Error = InvalidCustomerRef;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<CustomerRef> for String {
    fn from(customer: CustomerRef) -> Self {
        customer.0
    }
}

impl fmt::Display for CustomerRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One recorded association of a customer with a channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedChannel {
    pub customer: CustomerRef,
    pub connector: String,
    pub workspace: String,
    /// The provider's channel id.
    pub channel: String,
}

const COLUMNS: &str = "customer, connector, workspace, channel";

fn from_row(row: &Row<'_>) -> rusqlite::Result<RecordedChannel> {
    Ok(RecordedChannel {
        customer: CustomerRef(row.get(0)?),
        connector: row.get(1)?,
        workspace: row.get(2)?,
        channel: row.get(3)?,
    })
}

fn select(
    home: &Home,
    condition: &str,
    values: &[&str],
) -> Result<Vec<RecordedChannel>, ConversationError> {
    let found = RunnerState::new(home).read(|conn, path| {
        conn.prepare(&format!(
            "SELECT {COLUMNS} FROM customer_channels WHERE {condition} ORDER BY customer"
        ))
        .and_then(|mut statement| {
            statement
                .query_map(rusqlite::params_from_iter(values), from_row)?
                .collect()
        })
        .map_err(state::sql(path))
    })?;
    Ok(found.unwrap_or_default())
}

/// Every association of `company`, by customer.
pub(super) fn of_company(
    home: &Home,
    company: &ProjectSlug,
) -> Result<Vec<RecordedChannel>, ConversationError> {
    select(home, "company = ?1", &[company.as_str()])
}

/// The channel recorded for `customer`.
pub(super) fn of_customer(
    home: &Home,
    company: &ProjectSlug,
    customer: &CustomerRef,
) -> Result<Option<RecordedChannel>, ConversationError> {
    let found = select(
        home,
        "company = ?1 AND customer = ?2",
        &[company.as_str(), &customer.0],
    )?;
    Ok(found.into_iter().next())
}

/// The association that holds `channel` of `workspace`.
pub(super) fn of_channel(
    home: &Home,
    company: &ProjectSlug,
    workspace: &str,
    channel: &str,
) -> Result<Option<RecordedChannel>, ConversationError> {
    let found = select(
        home,
        "company = ?1 AND workspace = ?2 AND channel = ?3",
        &[company.as_str(), workspace, channel],
    )?;
    Ok(found.into_iter().next())
}

/// Record `association`, refused when its customer has a channel or its
/// channel a customer by now.
pub(super) fn record(
    home: &Home,
    company: &ProjectSlug,
    association: &RecordedChannel,
    now: Timestamp,
) -> Result<(), ConversationError> {
    let written = RunnerState::new(home).write::<_, StateError>(|tx| {
        tx.execute(
            "INSERT INTO customer_channels(company, customer, connector, workspace, channel, confirmed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
            params![
                company.as_str(),
                association.customer.0,
                association.connector,
                association.workspace,
                association.channel,
                now.to_string(),
            ],
        )
        .map_err(state::sql(&state::db_path(tx)))
    })?;
    if written == 0 {
        return Err(ConversationError::Refused(format!(
            "`{}` was given a channel, or the channel a customer, by another request meanwhile; `instrukt company customer-channel show` lists what is recorded",
            association.customer
        )));
    }
    Ok(())
}

/// Remove the association of `customer`; whether there was one.
pub(super) fn forget(
    home: &Home,
    company: &ProjectSlug,
    customer: &CustomerRef,
) -> Result<bool, ConversationError> {
    let removed = RunnerState::new(home).write::<_, StateError>(|tx| {
        tx.execute(
            "DELETE FROM customer_channels WHERE company = ?1 AND customer = ?2",
            params![company.as_str(), customer.0],
        )
        .map_err(state::sql(&state::db_path(tx)))
    })?;
    Ok(removed > 0)
}

#[cfg(test)]
mod tests {
    use super::CustomerRef;

    #[test]
    fn a_customer_is_named_by_its_system_and_its_identifier_there() {
        assert_eq!(
            " erpnext: Bakkerij Zon: Noord "
                .parse::<CustomerRef>()
                .map(String::from),
            Ok("erpnext:Bakkerij Zon: Noord".into())
        );
        for unnamed in ["Acme", "Acme Roofing:1", ":CUST-1", "erpnext: "] {
            assert!(unnamed.parse::<CustomerRef>().is_err(), "{unnamed}");
        }
    }
}
