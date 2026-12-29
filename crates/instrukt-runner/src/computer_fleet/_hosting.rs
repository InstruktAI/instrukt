//! What a build computer tells a home computer that wants to run a todo on
//! it (`project/instrukt/spec/feature/runner/build-computers`): whether it
//! takes work of a project and as what, and that a todo runs here from now
//! on. The home computer starts the session itself, through the runtime.

use instrukt_core::config::{Configuration, Current, Env};
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName};
use instrukt_core::machine::MachineId;
use instrukt_core::publication::PublishedRecord;
use jiff::Timestamp;

use crate::active_todos;
use crate::host_resources::disk_admits;
use crate::interfaces::{HostReply, HostedTodo, Offer, OpenOffer, ProjectRef, RunnerWiring};
use crate::runtime::{ExecutionRootMode, SessionPlace};
use crate::sessions::Sessions;
use crate::state::RunnerState;

/// What this computer needs to answer for itself.
pub(super) struct Hosting {
    home: Home,
    env: Env,
    current: Current,
    wiring: RunnerWiring,
}

/// Why a question cannot be answered with yes.
enum Declined {
    /// A lasting reason, for the one who asked.
    For(&'static str),
    /// Something failed here; asking again can go better.
    Now(String),
}

impl<E: std::fmt::Display> From<E> for Declined {
    fn from(error: E) -> Self {
        Self::Now(error.to_string())
    }
}

impl Hosting {
    pub(super) fn new(home: &Home, env: &Env, current: &Current, wiring: &RunnerWiring) -> Self {
        Self {
            home: home.clone(),
            env: env.clone(),
            current: current.clone(),
            wiring: wiring.clone(),
        }
    }

    /// Whether this computer takes a todo of `project` whose orchestrator is
    /// `role`.
    pub(super) fn offer(&self, project: &ProjectSlug, role: &RoleName) -> Offer {
        match self.open(project, role) {
            Ok(offer) => Offer::Open(Box::new(offer)),
            Err(Declined::For(reason)) => Offer::Closed {
                reason: reason.into(),
            },
            Err(Declined::Now(error)) => {
                tracing::warn!(event = "build_offer_failed", %project, %error);
                Offer::Closed {
                    reason: "this computer cannot take work now; its log holds the reason".into(),
                }
            }
        }
    }

    fn open(&self, project: &ProjectSlug, role: &RoleName) -> Result<OpenOffer, Declined> {
        let config = self.checkout(project)?;
        let sessions = Sessions::new(&self.home, &config, &self.env, &self.wiring.runtimes);
        let adapter = sessions.adapter()?;
        let root = config.project_root().ok_or(Declined::For(NO_CODE))?;
        let state = RunnerState::new(&self.home);
        let room = adapter.room(&self.home)?;
        if !room.strains.is_empty() || !disk_admits(&self.home, &state, &config) {
            return Err(Declined::For("it has no room for more work now"));
        }
        let (Some(work), Some(workflow)) = (&self.wiring.work, &self.wiring.workflow) else {
            return Err(Declined::For("it records no todos"));
        };
        let own = ProjectRef {
            slug: project.clone(),
            root: root.to_path_buf(),
        };
        let running = active_todos::count(&state, work, workflow.as_ref(), &own, None)?;
        let limit = usize::try_from(config.runner_max_active_todos()?.get()).unwrap_or(usize::MAX);
        let there = adapter
            .execution_root(root, ExecutionRootMode::Ensure)?
            .project_id
            .ok_or(Declined::For("the runtime there does not have the project"))?;
        let selection = crate::agents::select(
            &self.home,
            &config.agents()?.select(Some(role.as_str()), None)?,
            adapter.last_snapshot().as_ref().map(|seen| &seen.snapshot),
            Timestamp::now(),
        )?;
        Ok(OpenOffer {
            place: SessionPlace {
                environment: adapter.environment(&self.home)?,
                project: there,
            },
            selection: adapter.native_selection(&selection),
            idle_cores: room.idle_cores,
            places: limit.saturating_sub(running),
        })
    }

    /// Keeps that `hosted` runs here for its home computer `from`, with the
    /// code its session starts from.
    pub(super) fn host(&self, from: &MachineId, hosted: &HostedTodo) -> HostReply {
        let kept = || -> Result<(), Declined> {
            let config = self.checkout(&hosted.project)?;
            let work = self
                .wiring
                .work
                .as_ref()
                .ok_or(Declined::For("this computer records no todos"))?;
            let root = config.project_root().ok_or(Declined::For(NO_CODE))?;
            // The base home chose may be newer than what this checkout holds.
            git::run_remote(root, ["fetch", "--quiet", "--prune", "origin"])?;
            Ok(work.placements.host(from, hosted)?)
        };
        match kept() {
            Ok(()) => {
                tracing::info!(event = "todo_hosted", project = %hosted.project, todo = %hosted.slug);
                HostReply::Hosted
            }
            Err(Declined::For(reason)) => HostReply::Refused {
                reason: reason.into(),
            },
            Err(Declined::Now(error)) => {
                tracing::warn!(event = "todo_not_hosted", project = %hosted.project, todo = %hosted.slug, %error);
                HostReply::Pending
            }
        }
    }

    /// The configuration of this computer's checkout of `project`, once it
    /// is known to be a build computer.
    fn checkout(&self, project: &ProjectSlug) -> Result<Configuration, Declined> {
        if !self.current.get().global().runner_build_computer()? {
            return Err(Declined::For("it is not a build computer"));
        }
        let checkout = PublishedRecord::load(&self.home, project)?
            .ok_or(Declined::For(NO_CODE))?
            .checkout;
        Ok(Configuration::load(&self.home, Some(&checkout))?)
    }
}

const NO_CODE: &str = "it does not have the project's code";
