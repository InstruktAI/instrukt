//! What the one agent of a channel was given, and the changes noted for it
//! since, in `state/instrukt.db` (`channel_agents`, `channel_thread_notes`).
//!
//! Invariants:
//! - What a dispatched message carries is `offered`; it becomes `given` in the
//!   transaction that records the answer to that message or settles it, so a
//!   message that is tried again is offered the same changes again.
//! - A note is kept until a reading made after it was given.
//! - No message text is stored.
use instrukt_connector::ChannelNote;
use instrukt_core::ids::{ProjectSlug, SessionRef};
use instrukt_core::state_db::rusqlite::{OptionalExtension, Transaction, params};
use instrukt_runner::state::{self, RunnerState, StateError};
use jiff::Timestamp;

use super::_channel::Given;
use super::_store::{TurnKey, micros};
use super::ConversationError;

/// Something noted in one thread of a channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ThreadNote {
    pub thread: String,
    pub noted_us: i64,
    /// The message that was removed, when that is what happened.
    pub removed: Option<Removal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Removal {
    pub message: String,
    pub author: String,
    pub written_us: i64,
}

/// What the session `receiver` was given of `channel`: nothing when it was
/// never called there, or when another session was.
pub(super) fn given(
    state: &RunnerState,
    company: &ProjectSlug,
    connector: &str,
    channel: &str,
    receiver: Option<&SessionRef>,
) -> Result<Option<Given>, ConversationError> {
    let Some(receiver) = receiver else {
        return Ok(None);
    };
    recorded(
        state,
        "SELECT given FROM channel_agents WHERE company=?1 AND connector=?2 AND channel=?3 AND session=?4",
        params![company.as_str(), connector, channel, receiver.to_string()],
    )
}

/// What the agent of `channel` was given, whichever session it is.
pub(super) fn given_in_channel(
    state: &RunnerState,
    company: &ProjectSlug,
    connector: &str,
    channel: &str,
) -> Result<Option<Given>, ConversationError> {
    recorded(
        state,
        "SELECT given FROM channel_agents WHERE company=?1 AND connector=?2 AND channel=?3",
        params![company.as_str(), connector, channel],
    )
}

fn recorded(
    state: &RunnerState,
    sql: &str,
    values: impl instrukt_core::state_db::rusqlite::Params,
) -> Result<Option<Given>, ConversationError> {
    let raw = state
        .read(|conn, path| {
            conn.query_row(sql, values, |row| row.get::<_, Option<String>>(0))
                .optional()
                .map_err(state::sql(path))
        })?
        .flatten()
        .flatten();
    Ok(raw.as_deref().map(serde_json::from_str).transpose()?)
}

/// The changes noted in `channel` that no settled message was given yet.
pub(super) fn notes(
    state: &RunnerState,
    company: &ProjectSlug,
    connector: &str,
    channel: &str,
) -> Result<Vec<ThreadNote>, StateError> {
    Ok(state
        .read(|conn, path| {
            let mut query = conn
                .prepare(
                    "SELECT thread,message,author,written_us,noted_us FROM channel_thread_notes
                     WHERE company=?1 AND connector=?2 AND channel=?3 ORDER BY thread,message",
                )
                .map_err(state::sql(path))?;
            query
                .query_map(params![company.as_str(), connector, channel], |row| {
                    let message: String = row.get(1)?;
                    let author: Option<String> = row.get(2)?;
                    let written_us: Option<i64> = row.get(3)?;
                    Ok(ThreadNote {
                        thread: row.get(0)?,
                        noted_us: row.get(4)?,
                        removed: author.zip(written_us).map(|(author, written_us)| Removal {
                            message,
                            author,
                            written_us,
                        }),
                    })
                })
                .map_err(state::sql(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(state::sql(path))
        })?
        .unwrap_or_default())
}

/// Record `note` for the agent of its channel; the same one again only moves
/// its time.
pub(crate) fn note_channel_change(
    state: &RunnerState,
    company: &ProjectSlug,
    connector: &str,
    note: &ChannelNote,
    now: Timestamp,
) -> Result<(), StateError> {
    let removed = note.removed.as_ref();
    state.write(|tx| {
        tx.execute(
            "INSERT INTO channel_thread_notes(company,connector,channel,thread,message,author,written_us,noted_us)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(company,connector,channel,thread,message) DO UPDATE SET noted_us=excluded.noted_us",
            params![
                company.as_str(),
                connector,
                note.channel,
                note.thread,
                removed.map_or("", |post| post.id.as_str()),
                removed.map(|post| post.author.as_str()),
                removed.map(|post| micros(post.written_at)),
                micros(now)
            ],
        )
        .map_err(state::sql(&state::db_path(tx)))
        .map(|_| ())
    })
}

/// What a dispatched message gives the agent of `channel`.
#[derive(Debug, Clone, Copy)]
pub(super) struct Offer<'a> {
    pub channel: &'a str,
    /// [`Given`] as it is recorded once the message was answered or settled.
    pub given: &'a str,
}

/// Record what the message `k` gives, as part of dispatching it.
pub(super) fn offer_within(
    tx: &Transaction<'_>,
    k: &TurnKey<'_>,
    offer: Offer<'_>,
) -> Result<(), StateError> {
    tx.execute(
        "INSERT INTO channel_agents(company,connector,channel,offered,offered_by) VALUES (?1,?2,?3,?4,?5)
         ON CONFLICT(company,connector,channel) DO UPDATE SET offered=excluded.offered,offered_by=excluded.offered_by",
        params![k.company.as_str(), k.connector, offer.channel, offer.given, k.message],
    )
    .map_err(state::sql(&state::db_path(tx)))
    .map(|_| ())
}

/// What the message `k` carried counts as given from now on, to the session
/// its channel is bound to.
pub(super) fn settle_within(tx: &Transaction<'_>, k: &TurnKey<'_>) -> Result<(), StateError> {
    let channel: Option<String> = tx
        .query_row(
            "SELECT a.channel FROM channel_agents a JOIN conversation_turns t
               ON t.company=a.company AND t.connector=a.connector AND t.channel=a.channel AND t.message=a.offered_by
             WHERE t.company=?1 AND t.connector=?2 AND t.conversation=?3 AND t.message=?4",
            params![k.company.as_str(), k.connector, k.conversation, k.message],
            |row| row.get(0),
        )
        .optional()
        .map_err(state::sql(&state::db_path(tx)))?;
    let Some(channel) = channel else {
        return Ok(());
    };
    let of_channel = params![k.company.as_str(), k.connector, channel];
    tx.execute(
        "UPDATE channel_agents SET given=offered,offered=NULL,offered_by=NULL,
             session=(SELECT session FROM connected_conversations c
                      WHERE c.company=?1 AND c.connector=?2 AND c.conversation=?3 AND c.session_scope='channel')
         WHERE company=?1 AND connector=?2 AND channel=?3",
        of_channel,
    )
    .map_err(state::sql(&state::db_path(tx)))?;
    tx.execute(
        "DELETE FROM channel_thread_notes WHERE company=?1 AND connector=?2 AND channel=?3
           AND noted_us < (SELECT json_extract(given,'$.read_us') FROM channel_agents
                           WHERE company=?1 AND connector=?2 AND channel=?3)",
        of_channel,
    )
    .map_err(state::sql(&state::db_path(tx)))?;
    Ok(())
}

/// Drop what is kept of every channel that is not among `served`, a JSON list
/// of company, connector and channel; one without a connector names a company
/// whose settings could not be read. While a message its agent was given is
/// unsettled a channel keeps it, since that message can be tried again.
pub(super) fn prune_channels(state: &RunnerState, served: &str) -> Result<(), StateError> {
    const TABLES: [&str; 2] = ["channel_agents", "channel_thread_notes"];
    let dropped = |table: &str| {
        format!(
            "FROM {table} AS kept
             WHERE NOT EXISTS(SELECT 1 FROM json_each(?1) WHERE value->>0=kept.company
                 AND (value->>1 IS NULL OR (value->>1=kept.connector AND value->>2=kept.channel)))
               AND NOT EXISTS(SELECT 1 FROM conversation_turns t WHERE t.company=kept.company
                 AND t.connector=kept.connector AND t.channel=kept.channel AND t.settled_at IS NULL)"
        )
    };
    let [agents, notes] = TABLES.map(dropped);
    let needs_work = state
        .read(|conn, path| {
            conn.query_row(
                &format!("SELECT EXISTS(SELECT 1 {agents}) OR EXISTS(SELECT 1 {notes})"),
                [served],
                |row| row.get::<_, bool>(0),
            )
            .map_err(state::sql(path))
        })?
        .unwrap_or(false);
    if !needs_work {
        return Ok(());
    }
    state.write(|tx| {
        for rows in [&agents, &notes] {
            tx.execute(&format!("DELETE {rows}"), [served])
                .map_err(state::sql(&state::db_path(tx)))?;
        }
        Ok(())
    })
}
