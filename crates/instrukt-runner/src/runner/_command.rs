//! Admission precedes optional module wiring. A skipped wake never launches maintenance.
use std::path::Path;
use std::time::Duration;

use super::{RunnerContext, RunnerError, TickOutcome};
use crate::{
    installation::CommandDemand,
    interfaces::{CompanyPorts, RunnerWiring},
    thread_retention,
};
use instrukt_core::{
    config::{Admitted, Env},
    home::Home,
};
use jiff::{Timestamp, tz::TimeZone};

pub enum Command {
    Run { service: bool },
    Tick,
    CaptureActivity,
    MaintainRetention,
    MaintainSelfUpdate,
}

pub enum Maintenance {
    History,
    Activity,
    Retention,
    SelfUpdate { budget: Duration },
}

/// Ephemeral native identity returned by a launched finite maintenance worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerIdentity {
    /// Independent process-group child process ID.
    Process(u32),
    /// Ephemeral systemd user transient service unit name.
    TransientUnit(String),
}

/// Result of requesting startup of one finite maintenance worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// The worker started and runs independently of the launching wake.
    Started(WorkerIdentity),
    /// Startup definitely failed before any worker began executing.
    Refused(String),
    /// Submission timed out or ended ambiguously after the manager may already
    /// have started the worker.
    Uncertain(String),
}

pub struct Invocation<'a> {
    pub home: &'a Home,
    pub cwd: &'a Path,
    pub company: &'a dyn CompanyPorts,
    pub meter: &'a instrukt_outside::CallMeter,
}

impl Invocation<'_> {
    pub fn execute<E: From<RunnerError> + std::fmt::Display>(
        &self,
        command: Command,
        clock: impl Fn() -> Timestamp + Send + Sync + 'static,
        prepare: impl FnOnce() -> Result<(Env, RunnerWiring), E>,
        launch: impl Fn(Maintenance) -> Result<LaunchOutcome, E>,
    ) -> Result<TickOutcome, E> {
        let demand = match command {
            Command::Run { .. } => CommandDemand::Run,
            Command::Tick => CommandDemand::Tick,
            Command::CaptureActivity | Command::MaintainRetention => {
                let admitted = Admitted::load(self.home)
                    .map_err(RunnerError::from)?
                    .generation;
                let (env, wiring) = prepare()?;
                if matches!(command, Command::CaptureActivity) {
                    super::run_activity_capture(self.home, &env, &admitted, &wiring);
                } else if let Some(pass) =
                    thread_retention::Pass::prepare(self.home, &env, &admitted, &wiring)
                {
                    pass.run(clock(), &mut thread_retention::Reported::default());
                }
                return Ok(TickOutcome::Done);
            }
            Command::MaintainSelfUpdate => {
                let admitted = Admitted::load(self.home)
                    .map_err(RunnerError::from)?
                    .generation;
                let (env, wiring) = prepare()?;
                crate::self_update::maintenance_pass(
                    self.home,
                    &admitted,
                    &env,
                    wiring.company.as_deref(),
                    Some(self.meter),
                    &clock,
                );
                return Ok(TickOutcome::Done);
            }
        };
        demand.require(self.home, self.cwd, |generation| {
            self.company.demand(generation)
        })?;
        let (env, wiring) = prepare()?;
        let cx = RunnerContext {
            home: self.home,
            env: &env,
            tz: &TimeZone::system(),
            wiring: &wiring,
            reports: &crate::review::ProposalReports::default(),
            meter: self.meter,
        };
        if let Command::Run { service } = command {
            super::run(&cx, clock, Duration::from_secs(60), service)?;
        } else {
            let launch_self_update = |budget: Duration| -> LaunchOutcome {
                match launch(Maintenance::SelfUpdate { budget }) {
                    Ok(outcome) => outcome,
                    Err(err) => LaunchOutcome::Refused(err.to_string()),
                }
            };
            if super::tick_with_launcher(&cx, &clock, Some(&launch_self_update))?
                == TickOutcome::Busy
            {
                return Ok(TickOutcome::Busy);
            }
            if crate::history::enabled(self.home).map_err(RunnerError::from)? {
                let _ = launch(Maintenance::History)?;
            }
            let _ = launch(Maintenance::Activity)?;
            if Admitted::load(self.home)
                .map_err(RunnerError::from)?
                .generation
                .thread_retention()
                .is_some()
            {
                let _ = launch(Maintenance::Retention)?;
            }
        }
        Ok(TickOutcome::Done)
    }
}
