//! The invocation context every command receives.

use std::path::PathBuf;

use anyhow::Context as _;
use instrukt_core::home::{Home, Opening};
use instrukt_core::ids::ProjectSlug;

use crate::clock::Clock;
use crate::output::Output;

pub struct Ctx {
    pub github: std::sync::Arc<instrukt_todos::work::GitHubAccess>,
    /// Host-lifetime outside gate shared across capability-free screening
    /// consumers in this invocation (separate from GitHub App client reloads).
    pub screening_gate: instrukt_outside::Gate,
    /// Host-made outside-call meter shared across the invocation.
    pub meter: instrukt_outside::CallMeter,
    /// Process-invocation runtime registry sharing instance-scoped readiness state.
    pub runtimes: instrukt_runtime::RuntimeRegistry,
    /// The home (`$HOME/.instrukt`) of this invocation.
    pub home: Home,
    /// The caller's working directory.
    pub cwd: PathBuf,
    /// The working tree `cwd` lay in when the command opened, where opening it
    /// had to find out ([`Ctx::root`]).
    opened_in: Option<OpenedIn>,
    /// The command output writer.
    pub out: Output,
    /// The clock every command takes its time from.
    pub clock: Clock,
    pub receiver: Option<instrukt_runner::webhooks::PreparedReceiver>,
    /// Project the operation resolved, even when it later failed.
    pub activity_project: Option<ProjectSlug>,
    /// Optional pointer-only acted-on subject resolved during execution
    /// (for example, the canonical snippet ids actually delivered by
    /// `docs get --domain` or `docs get --closure`).
    pub activity_subject: Option<String>,
    /// Optional pointer reference produced by a command (commit SHA, stamp,
    /// artifact) recorded on its governed-activity entry.
    pub activity_ref: Option<String>,
}

impl Ctx {
    /// The context of a command that opens the home as `opening` reaches it
    /// (`authorization::opening`). A command opened for writing enters
    /// writing before anything else.
    pub fn open(opening: Opening) -> anyhow::Result<Self> {
        let home = Home::from_env()?.opened(opening);
        let cwd = std::env::current_dir().context("cannot read the working directory")?;
        let opened_in = match opening {
            Opening::Write => Some(enter_writing(&home, &cwd)?),
            _ => None,
        };
        let clock = Clock::from_process()?;
        let meter = instrukt_outside::CallMeter::with_clock(clock.shared());
        let screening_gate = instrukt_outside::Gate::new(
            clock.shared(),
            std::sync::Arc::new(std::time::Instant::now),
            instrukt_outside::Report::log(),
        );
        let github = std::sync::Arc::new(instrukt_todos::work::GitHubAccess::with_meter(
            home.clone(),
            meter.clone(),
        ));
        let runtimes = crate::runtimes::registry();
        Ok(Self {
            github,
            screening_gate,
            meter,
            runtimes,
            home,
            cwd,
            opened_in,
            out: Output::stdout(),
            clock,
            receiver: None,
            activity_project: None,
            activity_subject: None,
            activity_ref: None,
        })
    }

    /// Turns a context opened otherwise into a writing one, for a command
    /// that learns only once admitted that it writes: the home is opened for
    /// writing and the writing entry runs. Its GitHub access keeps the home
    /// it was built with.
    pub fn turn_writing(&mut self) -> anyhow::Result<()> {
        self.home = self.home.opened(Opening::Write);
        self.opened_in = Some(enter_writing(&self.home, &self.cwd)?);
        Ok(())
    }

    /// The working tree the caller stands in, `None` outside any, for what
    /// comes before the command acts: its admission, its switches and its
    /// wiring. Like `cwd` it is where the command started. What follows a
    /// change the command made asks git itself.
    pub fn root(&self) -> anyhow::Result<Option<PathBuf>> {
        match &self.opened_in {
            Some(OpenedIn(root)) => Ok(root.clone()),
            None => Ok(instrukt_core::git::worktree_root(&self.cwd)?),
        }
    }

    /// Turns a context opened otherwise into a writing one without reading any
    /// project layer in `cwd`, loading the global layer before converging
    /// `agents.yaml` so an older machine document is refused untouched.
    pub fn turn_writing_global(&mut self) -> anyhow::Result<()> {
        self.home = self.home.opened(Opening::Write);
        instrukt_core::config::Configuration::load(&self.home, None)?;
        instrukt_core::config::Agents::converge_file(&self.home)?;
        Ok(())
    }
}

/// The working tree a command was opened in, `None` outside any.
struct OpenedIn(Option<PathBuf>);

/// The writing entry: the agents file brought to its current state and the
/// configuration loaded, which refuses an older machine-owned document with
/// the `instrukt install` door (`project/instrukt/spec/feature/configuration/owned-files`).
fn enter_writing(home: &Home, cwd: &std::path::Path) -> anyhow::Result<OpenedIn> {
    instrukt_core::config::Agents::converge_file(home)?;
    let root = instrukt_core::git::worktree_root(cwd)?;
    instrukt_core::config::Configuration::load(home, root.as_deref())?;
    Ok(OpenedIn(root))
}
