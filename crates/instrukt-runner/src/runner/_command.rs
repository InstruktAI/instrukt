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
    Run {
        service: bool,
    },
    Tick {
        activity_capture: bool,
        retention_maintenance: bool,
    },
}

pub enum Maintenance {
    History,
    Activity,
    Retention,
}

pub struct Invocation<'a> {
    pub home: &'a Home,
    pub cwd: &'a Path,
    pub company: &'a dyn CompanyPorts,
    pub meter: &'a instrukt_outside::CallMeter,
}

impl Invocation<'_> {
    pub fn execute<E: From<RunnerError>>(
        &self,
        command: Command,
        clock: impl Fn() -> Timestamp + Send + Sync + 'static,
        prepare: impl FnOnce() -> Result<(Env, RunnerWiring), E>,
        launch: impl Fn(Maintenance) -> Result<(), E>,
    ) -> Result<TickOutcome, E> {
        let demand = match command {
            Command::Run { .. } => CommandDemand::Run,
            Command::Tick {
                activity_capture: false,
                retention_maintenance: false,
            } => CommandDemand::Tick,
            Command::Tick {
                activity_capture, ..
            } => {
                let admitted = Admitted::load(self.home)
                    .map_err(RunnerError::from)?
                    .generation;
                let (env, wiring) = prepare()?;
                if activity_capture {
                    super::run_activity_capture(self.home, &env, &admitted, &wiring);
                } else if let Some(pass) =
                    thread_retention::Pass::prepare(self.home, &env, &admitted, &wiring)
                {
                    pass.run(clock(), &mut thread_retention::Reported::default());
                }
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
            if super::tick(&cx, &clock)? == TickOutcome::Busy {
                return Ok(TickOutcome::Busy);
            }
            if crate::history::enabled(self.home).map_err(RunnerError::from)? {
                launch(Maintenance::History)?;
            }
            launch(Maintenance::Activity)?;
            if Admitted::load(self.home)
                .map_err(RunnerError::from)?
                .generation
                .thread_retention()
                .is_some()
            {
                launch(Maintenance::Retention)?;
            }
        }
        Ok(TickOutcome::Done)
    }
}
