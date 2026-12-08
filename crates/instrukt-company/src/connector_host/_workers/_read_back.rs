//! Per-connector watermark read-back scheduling on the host and monotonic clocks.
use std::time::{Duration, Instant};

use jiff::Timestamp;
use tokio::sync::{Notify, watch};

use crate::conversations::read_back::{self, ScanArgs, Scanned};

use super::super::{Connection, LOG_TARGET, after_failure, sleep_until, stopped};

/// Whether the host clock has reached a stored moment.
fn due(until: Timestamp, now: Timestamp) -> bool {
    now >= until
}

pub(super) async fn worker(
    connection: &Connection,
    mut stop: watch::Receiver<bool>,
    scans: &Notify,
) {
    let Connection {
        home, company, key, ..
    } = connection;
    let mut recheck: Option<Instant> = None;
    let mut waiting_until: Option<Timestamp> = None;
    while !*stop.borrow() {
        tokio::select! {
            biased;
            () = stopped(&mut stop) => break,
            () = scans.notified() => {}
            () = scan_deadline(connection, recheck, waiting_until) => {}
        }
        let admitted_gen = connection.current.get();
        let result = match connection.connectors.open(&admitted_gen, company, key) {
            Ok(connector) => {
                read_back::scan(ScanArgs {
                    home,
                    company,
                    key,
                    admitted: &admitted_gen,
                    env: &connection.env,
                    connector: connector.as_ref(),
                    publisher: connection.publisher.as_ref(),
                    alert_ports: connection.alert_ports.as_deref(),
                    clock: &|| connection.connectors.now(),
                    quit: &|| *stop.borrow(),
                })
                .await
            }
            Err(error) => Err(error),
        };
        match result {
            Err(error) => {
                if error.wait.is_none() {
                    tracing::warn!(target: LOG_TARGET, event = "connector_read_back_failed", company = %company, connector = key, error = %error);
                }
                recheck = Some(after_failure(error.wait.as_ref(), Instant::now()));
                waiting_until = None;
            }
            Ok(Scanned::Done) => {
                recheck = None;
                waiting_until = None;
            }
            Ok(Scanned::Waiting {
                pause: Some(pause), ..
            }) => {
                recheck = Some(pause);
                waiting_until = None;
            }
            Ok(Scanned::Waiting { until, pause: None }) => {
                recheck = None;
                waiting_until = Some(until);
            }
        }
    }
}

/// Provider Retry-After deadlines use the host clock, which can be advanced
/// independently of Tokio's clock. Re-read it only while a deadline is owed.
async fn scan_deadline(
    connection: &Connection,
    recheck: Option<Instant>,
    waiting_until: Option<Timestamp>,
) {
    const CLOCK_RECHECK: Duration = Duration::from_millis(200);
    if let Some(at) = recheck {
        sleep_until(at).await;
    } else if let Some(at) = waiting_until {
        loop {
            let now = connection.connectors.now();
            if due(at, now) {
                break;
            }
            sleep_until(Instant::now() + CLOCK_RECHECK).await;
        }
    } else {
        std::future::pending().await
    }
}

#[cfg(test)]
mod tests {
    use super::{Timestamp, due};

    #[test]
    fn a_stored_moment_is_due_once_the_host_clock_reaches_it() {
        let until: Timestamp = "2026-11-20T10:02:00Z".parse().unwrap();
        let micro = jiff::SignedDuration::from_micros(1);
        assert!(due(until, until));
        assert!(due(until, until + micro));
        assert!(!due(until, until - micro));
    }
}
