//! Opt-in per-test timing and stand-in stderr capture for macOS
//! speech-to-text stand-in tests (`INSTRUKT_STT_TIMINGS_DIR`).
//!
//! Active only when `INSTRUKT_STT_TIMINGS_DIR` is set and non-empty AND the
//! current test thread opted in via [`enable_for_current_thread`]. Every
//! helper is a cheap no-op otherwise.

use std::cell::Cell;
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const TIMINGS_DIR_ENV: &str = "INSTRUKT_STT_TIMINGS_DIR";

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
}

/// Opts the current test thread into diagnostic capture when
/// `INSTRUKT_STT_TIMINGS_DIR` is set.
pub fn enable_for_current_thread() {
    if timings_root().is_some() {
        ENABLED.with(|flag| flag.set(true));
    }
}

/// Whether diagnostic capture is active on the current test thread.
pub fn is_enabled() -> bool {
    ENABLED.with(Cell::get) && timings_root().is_some()
}

fn timings_root() -> Option<PathBuf> {
    std::env::var_os(TIMINGS_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn test_dir() -> Option<PathBuf> {
    if !ENABLED.with(Cell::get) {
        return None;
    }
    let root = timings_root()?;
    let thread = std::thread::current();
    let name = thread
        .name()
        .expect("stt_timings requires a named test thread");
    let sanitized: String = name
        .chars()
        .map(|ch| if ch == ':' || ch == '/' { '_' } else { ch })
        .collect();
    let dir = root.join(sanitized);
    std::fs::create_dir_all(&dir).expect("create stt_timings test directory");
    Some(dir)
}

fn epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after unix epoch")
        .as_millis()
}

/// Appends one timestamped line to `<test_dir>/timeline.log` and flushes
/// immediately so markers survive a nextest `SIGKILL` timeout.
pub fn record_line(line: &str) {
    let Some(dir) = test_dir() else {
        return;
    };
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("timeline.log"))
        .expect("open stt_timings timeline.log");
    writeln!(file, "{} {line}", epoch_ms()).expect("write stt_timings timeline.log");
    file.flush().expect("flush stt_timings timeline.log");
}

/// Opens `<test_dir>/stand-in.stderr` in append mode for `launchd.py`
/// (inherited by `whisper-server`).
pub fn stand_in_stderr() -> Option<File> {
    let dir = test_dir()?;
    Some(
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("stand-in.stderr"))
            .expect("open stt_timings stand-in.stderr"),
    )
}

/// Records the live `<INSTRUKT_LOG_DIR>/install.log` path so the CI collector
/// can still read it directly if nextest kills a timed-out test via `SIGKILL`
/// before `TranscriptionStandIn::drop` runs.
pub fn record_install_log_path(log_dir: &Path) {
    let Some(dir) = test_dir() else {
        return;
    };
    let install_log = log_dir.join("install.log");
    std::fs::write(
        dir.join("install-log-path.txt"),
        format!("{}\n", install_log.display()),
    )
    .expect("write stt_timings install-log-path.txt");
}

/// Copies `<log_dir>/install.log` into `<test_dir>/install.log` when present,
/// before `TestEnv::drop` deletes its `TempDir`.
pub fn copy_install_log(log_dir: &Path) {
    let Some(dir) = test_dir() else {
        return;
    };
    let source = log_dir.join("install.log");
    if source.is_file() {
        std::fs::copy(&source, dir.join("install.log")).expect("copy stt_timings install.log");
    }
}

/// RAII guard timing an `instrukt install` invocation on `timeline.log`.
pub struct InstallGuard {
    args: String,
    started: Instant,
    status: Option<ExitStatus>,
}

impl InstallGuard {
    pub fn set_status(&mut self, status: ExitStatus) {
        self.status = Some(status);
    }
}

impl Drop for InstallGuard {
    fn drop(&mut self) {
        let duration_ms = self.started.elapsed().as_millis();
        match self.status {
            Some(status) => record_line(&format!(
                "install_end args=\"{}\" status=\"{status}\" duration_ms={duration_ms}",
                self.args
            )),
            None => record_line(&format!(
                "install_end args=\"{}\" status=interrupted duration_ms={duration_ms}",
                self.args
            )),
        }
    }
}

/// Begins timing an `instrukt install` invocation when capture is active.
pub fn time_install<S: AsRef<OsStr>>(args: &[S]) -> Option<InstallGuard> {
    if !is_enabled() {
        return None;
    }
    let formatted = args
        .iter()
        .map(|arg| arg.as_ref().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    record_line(&format!("install_start args=\"{formatted}\""));
    Some(InstallGuard {
        args: formatted,
        started: Instant::now(),
        status: None,
    })
}

/// RAII guard timing a `conversing::wait` poll loop on `timeline.log`.
pub struct WaitGuard {
    what: String,
    started: Instant,
}

impl Drop for WaitGuard {
    fn drop(&mut self) {
        let duration_ms = self.started.elapsed().as_millis();
        record_line(&format!(
            "wait_end what=\"{}\" duration_ms={duration_ms}",
            self.what
        ));
    }
}

/// Begins timing a `conversing::wait` poll loop when capture is active.
pub fn time_wait(what: &str) -> Option<WaitGuard> {
    if !is_enabled() {
        return None;
    }
    record_line(&format!("wait_start what=\"{what}\""));
    Some(WaitGuard {
        what: what.to_owned(),
        started: Instant::now(),
    })
}
