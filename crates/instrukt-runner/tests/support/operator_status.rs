//! What `instrukt events status` shows, through the runner's public read
//! model, on a computer without GitHub or a scheduler.
use std::path::Path;

use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::interfaces::{AutomaticReviewReadiness, ProposalReadiness, ReviewReadiness};
use instrukt_runner::install::{Scheduler, SchedulerLocations, WakeUp};
use instrukt_runner::installation::{InstallScope, Request, events_status};
use instrukt_runner::interfaces::GitHubReadiness;
use instrukt_runner::runtime::RuntimeRegistry;
use jiff::Timestamp;

struct NoGitHub;

impl AutomaticReviewReadiness for NoGitHub {
    fn review_readiness(&self, _: &str, _: Timestamp) -> ReviewReadiness {
        ReviewReadiness::CannotAsk("no GitHub in this fixture".into())
    }
}

impl ProposalReadiness for NoGitHub {
    fn proposal_readiness(&self, _: &str, _: Timestamp) -> ReviewReadiness {
        ReviewReadiness::CannotAsk("no GitHub in this fixture".into())
    }
}

impl GitHubReadiness for NoGitHub {
    fn reflection_ready(
        &self,
        _: &str,
        _: Option<&instrukt_core::config::BoardRef>,
        _: Timestamp,
    ) -> Result<(), instrukt_core::github::AppError> {
        Err(instrukt_core::github::AppError::Unreachable)
    }
}

/// What the operator of `home` sees at `now`, its scheduler files under `root`.
pub(crate) fn operator_status(
    home: &Home,
    root: &Path,
    now: Timestamp,
) -> anyhow::Result<serde_json::Value> {
    let env = Env::default();
    let runtimes = RuntimeRegistry::new();
    let meter = instrukt_outside::CallMeter::new();
    let request = Request {
        home,
        cwd: root,
        env: &env,
        runtimes: &runtimes,
        scheduler: Scheduler::Crontab,
        wake: WakeUp {
            home,
            locations: SchedulerLocations {
                systemd: root.join("systemd"),
                launch_agents: root.join("launch-agents"),
                crontab_file: Some(root.join("crontab")),
                environment: Default::default(),
            },
            executable: root,
            path_env: "",
        },
        check: true,
        scope: InstallScope::Events,
        github: &NoGitHub,
        now,
        company: None,
        migrations: Default::default(),
        migrated: false,
        defer_runner_restart: false,
        meter: &meter,
        release_docs: None,
        registrations: Default::default(),
    };
    Ok(events_status(&request)?)
}
