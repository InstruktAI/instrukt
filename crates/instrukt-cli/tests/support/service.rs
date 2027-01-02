//! The long-lived runner service on a clock the test moves, one round at a
//! time. It keeps its credentials from round to round, as `tick` processes
//! do not.

use std::time::Duration;

use instrukt_core::fsx::LockGuard;
use instrukt_core::home::Home;
use instrukt_runner::state::RunnerState;
use instrukt_runner::ticks;
use jiff::{SignedDuration, Timestamp};

use super::conversing::Running;
use crate::common::github::{FakeGitHub, sync_auth_clock};
use crate::common::{TestEnv, wait_until};

/// Longer than any round on a loaded computer.
const ROUND: Duration = Duration::from_secs(40);

pub struct Service {
    home: Home,
    clock: std::path::PathBuf,
    now: Timestamp,
    /// Held between rounds: the service takes it to begin one.
    parked: Option<LockGuard>,
    _runner: Running,
}

impl Service {
    /// Starts `instrukt run` at `now` and waits for its first round, the
    /// sweep. Later commands of `env` read the same clock.
    pub fn start(env: &mut TestEnv, now: Timestamp) -> anyhow::Result<Self> {
        let clock = env.path("service-clock");
        set(&clock, now)?;
        let pointer = format!("@{}", clock.display());
        env.set_env("INSTRUKT_NOW", &pointer);
        sync_auth_clock(env.home(), Some(&pointer));
        let runner = Running::spawn(
            env.instrukt_process(env.home())
                .arg("run")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        );
        let mut service = Self {
            home: Home::at_user_home(env.home().to_path_buf()),
            clock,
            now,
            parked: None,
            _runner: runner,
        };
        service.finish_round()?;
        Ok(service)
    }

    /// The round `minutes` after the last one, and what it asked GitHub about
    /// `repository`: each path without the repository, with its status.
    pub fn round(
        &mut self,
        github: &FakeGitHub,
        repository: &str,
        minutes: i64,
    ) -> anyhow::Result<Vec<(String, u16)>> {
        let before = github.requests()?.len();
        self.now += SignedDuration::from_mins(minutes);
        set(&self.clock, self.now)?;
        drop(self.parked.take());
        self.finish_round()?;
        let prefix = format!("/repos/{repository}");
        Ok(github.requests()?[before..]
            .iter()
            .filter_map(|request| {
                let path = request.path.strip_prefix(&prefix)?;
                // Issuing a credential looks the installation up.
                (path != "/installation").then(|| (path.to_owned(), request.status))
            })
            .collect())
    }

    pub fn now(&self) -> Timestamp {
        self.now
    }

    /// Releases the dispatch lock so the live service finishes its parked round
    /// (at `now + 1m`) and rests in its wait loop with the test clock synced.
    pub fn rest(&mut self) {
        self.now += SignedDuration::from_mins(1);
        drop(self.parked.take());
        let state = RunnerState::new(&self.home);
        let expected = self.now;
        wait_until(
            "the service to finish its parked round and rest",
            ROUND,
            || ticks::last_wakeup(&state).is_ok_and(|at| at == Some(expected)),
        );
    }

    /// Moves the service's test clock forward by `secs` seconds without
    /// waiting in real time.
    pub fn advance_secs(&mut self, secs: i64) -> anyhow::Result<()> {
        self.now += SignedDuration::from_secs(secs);
        set(&self.clock, self.now)?;
        Ok(())
    }

    /// Waits for the round at `now` to begin and holds the service before the
    /// next one. It admits its files before it asks for the lock, so a later
    /// admission says that this round is over.
    fn finish_round(&mut self) -> anyhow::Result<()> {
        let state = RunnerState::new(&self.home);
        wait_until("the round to begin", ROUND, || {
            ticks::last_wakeup(&state).is_ok_and(|at| at == Some(self.now))
        });
        let lock = self.home.state_dir().join("runtime-dispatch.lock");
        self.parked = Some(LockGuard::acquire(&lock, ROUND)?);
        let next = self.now + SignedDuration::from_mins(1);
        set(&self.clock, next)?;
        let admission = self.home.runner_admission_file();
        wait_until("the round to end", ROUND, || {
            let text = std::fs::read_to_string(&admission).unwrap_or_default();
            let admitted: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            admitted["at"] == next.to_string()
        });
        Ok(())
    }
}

/// Replaced whole, so the service never reads it half written.
fn set(clock: &std::path::Path, now: Timestamp) -> std::io::Result<()> {
    let next = clock.with_extension("next");
    std::fs::write(&next, now.to_string())?;
    std::fs::rename(&next, clock)
}
