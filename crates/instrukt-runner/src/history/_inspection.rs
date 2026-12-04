//! Bound sidecar-free inspection without teaching history SQLite/WAL recovery.
use super::{_db, HistoryError};
use instrukt_core::{
    home::{Home, Opening},
    state_db::rusqlite::{Connection, InterruptHandle},
};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// Caps one inspected image: the main file plus its WAL/journal input.
/// Reconstruction and SQLite can hold several copies of an admitted image, so
/// this cap, `MAX_TOTAL_BYTES` and the concurrent-permit limit in
/// `Permit::acquire` together bound inspection memory.
const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

pub(super) struct Budget {
    deadline: Instant,
    remaining: u64,
}
impl Budget {
    pub fn new(timeout: Duration) -> Self {
        Self {
            deadline: Instant::now() + timeout,
            remaining: MAX_TOTAL_BYTES,
        }
    }
    fn remaining_time(&self) -> Result<Duration, HistoryError> {
        self.deadline
            .checked_duration_since(Instant::now())
            .ok_or(HistoryError::InspectionBudget)
    }
    fn admit(&mut self, path: &Path) -> Result<(), HistoryError> {
        self.remaining_time()?;
        let mut bytes = 0_u64;
        for suffix in ["", "-wal", "-journal"] {
            let mut file = path.as_os_str().to_os_string();
            file.push(suffix);
            match std::fs::symlink_metadata(std::path::PathBuf::from(file)) {
                Ok(metadata) => bytes = bytes.saturating_add(metadata.len()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(HistoryError::Io {
                        path: path.into(),
                        source,
                    });
                }
            }
        }
        if bytes > MAX_IMAGE_BYTES || bytes > self.remaining {
            tracing::warn!(
                event = "history_inspection_over_budget",
                bytes,
                limit = MAX_IMAGE_BYTES,
                remaining = self.remaining
            );
            return Err(HistoryError::InspectionBudget);
        }
        self.remaining -= bytes;
        Ok(())
    }
}

struct Permit;
impl Permit {
    fn acquire() -> Result<Self, HistoryError> {
        let mut active = ACTIVE.load(Ordering::Acquire);
        loop {
            if active >= 2 {
                return Err(HistoryError::InspectionBudget);
            }
            match ACTIVE.compare_exchange_weak(
                active,
                active + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(Self),
                Err(observed) => active = observed,
            }
        }
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Copy)]
pub(super) enum Readiness {
    Dialogue,
    Outcomes,
    Requests,
}
enum Event<T> {
    Started(InterruptHandle),
    Finished(Result<Option<T>, HistoryError>),
}

/// A timed-out caller starts no next image. Its bounded acquisition may still
/// finish, holding a permit until its connection is dropped; an acquired SQL
/// query is interrupted immediately. No writer or copied-image migration exists.
pub(super) fn query<T: Send + 'static>(
    home: &Home,
    budget: &mut Budget,
    readiness: Readiness,
    read: impl FnOnce(&Connection) -> Result<T, HistoryError> + Send + 'static,
) -> Result<Option<T>, HistoryError> {
    budget.admit(&match readiness {
        Readiness::Requests => home.history_requests_db_file(),
        _ => home.history_db_file(),
    })?;
    let permit = Permit::acquire()?;
    let home = home.opened(Opening::Quiet);
    let (send, receive) = mpsc::channel();
    let worker = std::thread::Builder::new()
        .name("history-inspection".into())
        .spawn(move || {
            let result = (|| {
                let connection = match readiness {
                    Readiness::Dialogue => _db::inspect(&home)?,
                    Readiness::Outcomes => _db::snapshot(&home)?,
                    Readiness::Requests => super::_requests::inspect(&home)?,
                };
                let Some(connection) = connection else {
                    return Ok(None);
                };
                if send
                    .send(Event::Started(connection.get_interrupt_handle()))
                    .is_err()
                {
                    return Ok(None);
                }
                let result = read(&connection);
                drop(connection);
                result.map(Some)
            })();
            drop(permit);
            if send.send(Event::Finished(result)).is_err() {
                tracing::debug!(event = "history_inspection_caller_ended");
            }
        })
        .map_err(|source| HistoryError::Io {
            path: "history inspection worker".into(),
            source,
        })?;
    let mut interrupt: Option<InterruptHandle> = None;
    loop {
        let remaining = match budget.remaining_time() {
            Ok(remaining) => remaining,
            Err(error) => {
                if let Some(handle) = interrupt {
                    handle.interrupt();
                }
                return Err(error);
            }
        };
        match receive.recv_timeout(remaining) {
            Ok(Event::Started(handle)) => interrupt = Some(handle),
            Ok(Event::Finished(result)) => {
                if worker.join().is_err() {
                    return Err(HistoryError::Source(
                        "history inspection worker ended unexpectedly".into(),
                    ));
                }
                budget.remaining_time()?;
                return result;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(handle) = interrupt {
                    handle.interrupt();
                }
                return Err(HistoryError::InspectionBudget);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(HistoryError::Source(
                    "history inspection worker ended unexpectedly".into(),
                ));
            }
        }
    }
}
