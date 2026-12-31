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
    /// The working tree the caller stands in, if any.
    pub root: Option<&'a Path>,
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
                } else {
                    let _ = crate::jailed::maintain_helpdesk(self.home, &admitted, clock());
                    if let Some(pass) =
                        thread_retention::Pass::prepare(self.home, &env, &admitted, &wiring)
                    {
                        pass.run(clock(), &mut thread_retention::Reported::default());
                    }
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
        demand.require(self.home, self.root, |generation| {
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
            let phase = super::tick_phase(&cx, &clock, Some(&launch_self_update))?;
            if phase.outcome == TickOutcome::Busy {
                return Ok(TickOutcome::Busy);
            }
            // Read again, since the tick can have changed what is admitted.
            // Every worker is decided on from this one read, before any starts.
            let admitted_after_tick = Admitted::load(self.home)
                .map_err(|error| crate::history::HistoryError::Source(error.to_string()))
                .map_err(RunnerError::from)?
                .generation;
            let history_needed = admitted_after_tick
                .history_enabled()
                .map_err(RunnerError::from)?;
            let helpdesk_retention_needed = self.home.helpdesk_db_file().exists()
                || admitted_after_tick
                    .companies()
                    .iter()
                    .any(|c| c.jailed_runtime.is_some());
            let retention_needed =
                admitted_after_tick.thread_retention().is_some() || helpdesk_retention_needed;
            if history_needed {
                let _ = launch(Maintenance::History)?;
            }
            let _ = launch(Maintenance::Activity)?;
            if retention_needed {
                let _ = launch(Maintenance::Retention)?;
            }
            if phase.feedback_due {
                let clock: std::sync::Arc<dyn Fn() -> Timestamp + Send + Sync> =
                    std::sync::Arc::new(clock);
                if let Err(error) = crate::feedback::run_curation_pass(
                    self.home,
                    &env,
                    &wiring,
                    std::sync::Arc::clone(&clock),
                    self.meter,
                    &|| false,
                ) {
                    tracing::warn!(event = "feedback_curation_failed", %error);
                }
                if !self.meter.is_empty() {
                    let flush_now = clock();
                    crate::outside_calls::record_handover(self.home, self.meter.drain(), flush_now);
                    match instrukt_core::config::Configuration::load_global(self.home) {
                        Ok(global) => {
                            crate::outside_calls::notify_nearing_allowances(
                                self.home,
                                &global,
                                &env,
                                wiring.company.as_deref(),
                                flush_now,
                            );
                        }
                        Err(error) => {
                            tracing::warn!(
                                event = "feedback_curation_allowance_notify_skipped",
                                %error,
                            );
                        }
                    }
                }
            }
        }
        Ok(TickOutcome::Done)
    }
}
