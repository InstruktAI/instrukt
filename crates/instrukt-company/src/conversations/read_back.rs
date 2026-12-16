//! Minimal watermark-based reconnect read-back scanner publishing offline
//! messages within the answering bound to `INSTRUKT_CONVERSATIONS` and
//! surfacing older missed messages via operator anomaly notification.
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use instrukt_connector::{Connector, ConnectorError};
use instrukt_core::config::{Admitted, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db;
use instrukt_runner::interfaces::{CompanyPorts, ConversationPublisher};
use instrukt_runner::state::{self, RunnerState, StateError};
use jiff::{SignedDuration, Timestamp};

use super::_intake::retain_incoming;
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

pub(super) fn legacy_store_path(home: &Home) -> PathBuf {
    home.state_dir().join("connector-read-back.sqlite")
}

/// Read the legacy `retained_until` for each company and connector before
/// state migration, refusing symbolic links and leaving the store untouched.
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

/// Runs synchronous SQLite/filesystem work off a multi-thread Tokio worker
/// without panicking if called under a `current_thread` test runtime.
pub(super) fn blocking<R>(work: impl FnOnce() -> R) -> R {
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
            if !seen_in_pass.insert((item.conversation.clone(), item.message.clone())) {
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
                    if let Err(error) = retain_incoming(publisher, company, item) {
                        let cause = error.to_string();
                        let _ = blocking(|| {
                            record_watermark_failure(&state, company, key, &cause, clock())
                        });
                        return Err(error);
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use instrukt_connector::{
        Admission, AnswerError, AnswerReceipt, CapturedSource, Connector, ConnectorError,
        ContextSelector, Inbox, Incoming, Limits, Place, PostOrigin, ReadBackError, ReadBackPage,
    };
    use instrukt_core::config::{Admitted, Env, GLOBAL_SCHEMA_VERSION};
    use instrukt_core::home::Home;
    use instrukt_core::ids::ProjectSlug;
    use instrukt_runner::interfaces::ConversationPublisher;
    use jiff::Timestamp;
    use tokio::sync::watch;

    use super::{ScanArgs, Scanned, scan};
    use crate::conversations::InboundConversationMessage;

    struct PagedConnector {
        pages: Vec<Vec<(Incoming, String)>>,
    }

    #[async_trait]
    impl Connector for PagedConnector {
        fn limits(&self) -> Limits {
            Limits {
                message_chars: 1_000,
                working_refresh: None,
            }
        }
        async fn listen(
            &self,
            _: Arc<dyn Inbox>,
            _: watch::Receiver<bool>,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
        async fn read_back_page(
            &self,
            _from: Timestamp,
            position: Option<String>,
        ) -> Result<ReadBackPage, ReadBackError> {
            let idx: usize = position.as_deref().map_or(0, |p| p.parse().unwrap());
            let items = self.pages.get(idx).cloned().unwrap_or_default();
            let next = (idx + 1 < self.pages.len()).then(|| (idx + 1).to_string());
            Ok(ReadBackPage { items, next })
        }
        async fn admit(&self, _: &str) -> Admission {
            Admission::NotOwn
        }
        async fn capture(
            &self,
            _: &str,
            _: &str,
            text: &str,
            _: instrukt_connector::RequestContext<'_>,
            _: &mut dyn ContextSelector,
        ) -> Result<CapturedSource, ConnectorError> {
            Ok(CapturedSource {
                display: None,
                fallback_label: None,
                text: text.to_owned(),
                selected_newest_first: Vec::new(),
                attachments: None,
            })
        }
        async fn answer(
            &self,
            _: &str,
            _: &str,
            _: Option<&PostOrigin>,
            _: instrukt_connector::RequestContext<'_>,
        ) -> Result<AnswerReceipt, AnswerError> {
            Ok(AnswerReceipt::default())
        }
        async fn turn_away(
            &self,
            _: &str,
            _: &str,
            _: instrukt_connector::RequestContext<'_>,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
        async fn unavailable_notice(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: instrukt_connector::RequestContext<'_>,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
        fn place(&self, c: &str, m: &str) -> Place {
            Place(c.into(), m.into())
        }
        async fn status(
            &self,
            _: &Place,
            _: Option<&str>,
            _: instrukt_connector::RequestContext<'_>,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
    }

    struct RecordingPublisher {
        published: Mutex<Vec<(String, InboundConversationMessage)>>,
    }

    impl ConversationPublisher for RecordingPublisher {
        fn publish(&self, msg_id: &str, payload: Vec<u8>) -> Result<(), String> {
            let decoded: InboundConversationMessage =
                serde_json::from_slice(&payload).map_err(|e| e.to_string())?;
            self.published
                .lock()
                .unwrap()
                .push((msg_id.to_owned(), decoded));
            Ok(())
        }
    }

    fn incoming(conversation: &str, message: &str, written_at: Timestamp) -> Incoming {
        Incoming {
            connector: "teams".into(),
            conversation: conversation.into(),
            message: message.into(),
            sender: "U1".into(),
            written_at,
            text: format!("body {conversation}:{message}"),
            is_direct: false,
            thread: None,
            attachments: Vec::new(),
            registration: None,
            reply_reference: None,
        }
    }

    #[tokio::test]
    async fn scan_deduplicates_identical_pairs_and_preserves_distinct_prefix_sharing_conversations()
    {
        let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(root.path().to_path_buf());
        instrukt_core::fsx::create_dir_all(home.state_dir()).unwrap();
        instrukt_core::fsx::write(
            home.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"),
        )
        .unwrap();
        let admitted = Admitted::load(&home).unwrap().generation;
        let company = ProjectSlug::parse("acme").unwrap();
        let now: Timestamp = "2026-12-01T12:00:00Z".parse().unwrap();
        let t1: Timestamp = "2026-12-01T11:00:00Z".parse().unwrap();
        let t2: Timestamp = "2026-12-01T11:05:00Z".parse().unwrap();

        // Page 0 carries a recovered broadcast duplicate plus a conversation sharing the
        // `team/` prefix; page 1 repeats the broadcast and carries a second conversation
        // under the same `team/` prefix with the identical local message id `msg-1`.
        let connector = PagedConnector {
            pages: vec![
                vec![
                    (
                        incoming("C1/root-1", "1700.0005", t1),
                        "https://example.test/p1".into(),
                    ),
                    (
                        incoming("team/alpha", "msg-1", t2),
                        "https://example.test/p2".into(),
                    ),
                ],
                vec![
                    (
                        incoming("C1/root-1", "1700.0005", t1),
                        "https://example.test/p1".into(),
                    ),
                    (
                        incoming("team/beta", "msg-1", t2),
                        "https://example.test/p3".into(),
                    ),
                ],
            ],
        };
        let publisher = RecordingPublisher {
            published: Mutex::new(Vec::new()),
        };
        let outcome = scan(ScanArgs {
            home: &home,
            company: &company,
            key: "teams",
            admitted: &admitted,
            env: &Env::default(),
            connector: &connector,
            publisher: &publisher,
            alert_ports: None,
            clock: &|| now,
            quit: &|| false,
        })
        .await
        .unwrap();
        assert_eq!(outcome, Scanned::Done);

        let recorded = publisher.published.lock().unwrap();
        let pairs: Vec<(String, String)> = recorded
            .iter()
            .map(|(_, m)| (m.incoming.conversation.clone(), m.incoming.message.clone()))
            .collect();
        assert_eq!(pairs.len(), 3);
        assert_eq!(pairs[0], ("C1/root-1".into(), "1700.0005".into()));
        assert!(pairs.contains(&("team/alpha".into(), "msg-1".into())));
        assert!(pairs.contains(&("team/beta".into(), "msg-1".into())));
    }
}
