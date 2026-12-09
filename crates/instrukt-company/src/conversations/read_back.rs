//! Minimal watermark-based reconnect read-back scanner publishing offline
//! messages within the answering bound to `INSTRUKT_CONVERSATIONS` and
//! surfacing older missed messages via operator anomaly notification.
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use instrukt_connector::{Connector, ConnectorError, Incoming};
use instrukt_core::config::{Admitted, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db;
use instrukt_runner::interfaces::{CompanyPorts, ConversationPublisher};
use instrukt_runner::state::{self, RunnerState, StateError};
use jiff::{SignedDuration, Timestamp};

use super::_intake::{InboundConversationMessage, message_id};
use super::_store::{
    TurnKey, advance_watermark, micros, read_watermark, record_watermark_failure, turn_exists,
};
use super::LOG_TARGET;

/// Window back from the scan start within which offline addressed messages are
/// published for answering (`conversations` spec).
pub const ANSWERING_BOUND: SignedDuration = SignedDuration::from_hours(24);
/// Overlap before a saved reconnect watermark to avoid boundary skips;
/// JetStream native `Nats-Msg-Id` deduplication drops repeats.
pub const SCAN_OVERLAP: SignedDuration = SignedDuration::from_secs(60);

fn legacy_store_path(home: &Home) -> PathBuf {
    home.state_dir().join("connector-read-back.sqlite")
}

/// Read-only pre-reader for schema v50 → v51 upgrades (`installation/_upgrade.rs`):
/// reads `retained_until` per `(company, connector)` from a legacy
/// `state/connector-read-back.sqlite` if present, refusing symbolic links.
pub(crate) fn legacy_retained_until(
    home: &Home,
) -> Result<BTreeMap<(String, String), i64>, StateError> {
    let path = legacy_store_path(home);
    for file in [
        path.clone(),
        path.with_extension("sqlite-journal"),
        path.with_extension("sqlite-wal"),
        path.with_extension("sqlite-shm"),
    ] {
        if std::fs::symlink_metadata(&file).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(StateError::Symlink { path: file });
        }
    }
    let Some(conn) = state_db::inspect_file(&path)? else {
        return Ok(BTreeMap::new());
    };
    let db_path = state::db_path(&conn);
    let has_scans: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='scans')",
            [],
            |row| row.get(0),
        )
        .map_err(state::sql(&db_path))?;
    if !has_scans {
        return Ok(BTreeMap::new());
    }
    let mut query = conn
        .prepare(
            "SELECT company, connector, retained_until FROM scans WHERE retained_until IS NOT NULL",
        )
        .map_err(state::sql(&db_path))?;
    let rows = query
        .query_map([], |row| {
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(state::sql(&db_path))?
        .collect::<Result<BTreeMap<_, _>, _>>()
        .map_err(state::sql(&db_path))?;
    Ok(rows)
}

/// Where one reconnect scan pass left the connector's read-back.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Scanned {
    /// Scan finished (or exited cleanly on shutdown).
    Done,
    /// The provider returned an outside-gate wait; retry once `until` / `pause` passes.
    Waiting {
        until: Timestamp,
        pause: Option<Instant>,
    },
}

pub(crate) struct ScanArgs<'a> {
    pub home: &'a Home,
    pub company: &'a ProjectSlug,
    pub key: &'a str,
    pub admitted: &'a Admitted,
    pub env: &'a Env,
    pub connector: &'a dyn Connector,
    pub publisher: &'a dyn ConversationPublisher,
    pub alert_ports: Option<&'a dyn CompanyPorts>,
    pub clock: &'a (dyn Fn() -> Timestamp + Sync),
    pub quit: &'a (dyn Fn() -> bool + Sync),
}

fn failed(error: impl std::fmt::Display) -> ConnectorError {
    ConnectorError::new(error.to_string())
}

fn channel(item: &Incoming) -> &str {
    item.conversation
        .split_once('/')
        .map_or(&item.conversation, |(channel, _)| channel)
}

/// Runs synchronous SQLite/filesystem work off a multi-thread Tokio worker
/// without panicking if called under a `current_thread` test runtime.
fn blocking<R>(work: impl FnOnce() -> R) -> R {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(work)
        }
        _ => work(),
    }
}

/// Run one reconnect read-back scan for `(company, key)`:
/// - Absent/`NULL` watermark starts at `scan_started - ANSWERING_BOUND`.
/// - Saved watermark starts at `watermark_us - SCAN_OVERLAP`.
/// - Addressed messages with `written_at >= scan_started - ANSWERING_BOUND`
///   publish to `INSTRUKT_CONVERSATIONS` with deterministic `Nats-Msg-Id`.
/// - Older addressed messages (`written_at < scan_started - ANSWERING_BOUND`)
///   discovered when a prior watermark exists are surfaced via operator
///   anomaly notification without a persistent 30-day ledger.
/// - Only a completed scan advances `connector_watermarks.watermark_us`.
pub(crate) async fn scan(args: ScanArgs<'_>) -> Result<Scanned, ConnectorError> {
    let ScanArgs {
        home,
        company,
        key,
        admitted,
        env,
        connector,
        publisher,
        alert_ports,
        clock,
        quit,
    } = args;
    let state = RunnerState::new(home);
    let saved_watermark = blocking(|| read_watermark(&state, company, key))
        .map_err(failed)?
        .and_then(|record| record.watermark_us);
    let scan_started = clock();
    let answer_from = scan_started - ANSWERING_BOUND;
    let from = match saved_watermark {
        Some(wm_us) => Timestamp::from_microsecond(wm_us).map_err(failed)? - SCAN_OVERLAP,
        None => answer_from,
    };

    let mut position: Option<String> = None;
    let mut seen_in_pass: HashSet<(String, String)> = HashSet::new();
    let mut to_publish: Vec<instrukt_connector::Incoming> = Vec::new();

    while !quit() {
        let page = match connector.read_back_page(from, position).await {
            Ok(page) => page,
            Err(error) => {
                let cause = error.to_string();
                let now = clock();
                if let Err(db_err) =
                    blocking(|| record_watermark_failure(&state, company, key, &cause, now))
                {
                    tracing::warn!(target: LOG_TARGET, event = "connector_watermark_failure_unrecorded", company = %company, connector = key, error = %db_err);
                }
                return match error.wait {
                    Some(wait) => Ok(Scanned::Waiting {
                        until: wait.at(),
                        pause: (!wait.named()).then(|| wait.until()),
                    }),
                    None => Err(failed(error)),
                };
            }
        };
        if quit() {
            return Ok(Scanned::Done);
        }

        for (item, link) in page.items {
            if item.connector != key {
                let err = failed("unexpected connector during read-back");
                let _ = blocking(|| {
                    record_watermark_failure(&state, company, key, &err.to_string(), clock())
                });
                return Err(err);
            }
            if item.written_at > scan_started {
                continue;
            }
            if !seen_in_pass.insert((channel(&item).to_owned(), item.message.clone())) {
                continue;
            }
            if item.written_at >= answer_from {
                to_publish.push(item);
            } else if saved_watermark.is_some() {
                let turn_key = TurnKey {
                    company,
                    connector: key,
                    conversation: &item.conversation,
                    message: &item.message,
                };
                let known = blocking(|| turn_exists(&state, &turn_key)).map_err(failed)?;
                if !known {
                    let reference = format!("{company}:{key}:{}", item.conversation);
                    let config = admitted.global().clone();
                    let env_clone = env.clone();
                    let link_owned = link.clone();
                    blocking(|| {
                        instrukt_runner::anomaly::notify(
                            home,
                            &config,
                            &env_clone,
                            alert_ports,
                            &reference,
                            Some(link_owned.as_str()),
                            clock(),
                        )
                    });
                }
            }
        }

        match page.next {
            Some(next) => position = Some(next),
            None => {
                // Provider history pages arrive newest-first; publish the
                // collected answerable backlog oldest-first (`written_at`,
                // message id tie-break) so same-conversation deliveries preserve
                // written order.
                to_publish.sort_by(|a, b| {
                    a.written_at
                        .cmp(&b.written_at)
                        .then_with(|| a.message.cmp(&b.message))
                });
                for item in to_publish {
                    if quit() {
                        return Ok(Scanned::Done);
                    }
                    let msg_id = message_id(company.as_str(), &item);
                    let payload = serde_json::to_vec(&InboundConversationMessage {
                        company: company.to_string(),
                        incoming: item,
                    })
                    .map_err(failed)?;
                    if let Err(error) = blocking(|| publisher.publish(&msg_id, payload)) {
                        let cause = error.to_string();
                        let _ = blocking(|| {
                            record_watermark_failure(&state, company, key, &cause, clock())
                        });
                        return Err(failed(error));
                    }
                }
                let completed_at = clock();
                blocking(|| {
                    advance_watermark(&state, company, key, micros(scan_started), completed_at)
                })
                .map_err(failed)?;
                return Ok(Scanned::Done);
            }
        }
    }

    Ok(Scanned::Done)
}
