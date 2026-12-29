//! What a build computer tells a home computer that wants to run a todo on
//! it (`project/instrukt/spec/feature/runner/build-computers`): whether it
//! takes work of a project and as what, and that a todo runs here from now
//! on. The home computer starts the session itself, through the runtime.

use instrukt_core::config::{Configuration, Current, Env};
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName};
use instrukt_core::machine::{self, MachineId};
use instrukt_core::publication::PublishedRecord;
use jiff::Timestamp;

use crate::active_todos;
use crate::build_computers::proof;
use crate::host_resources::disk_admits;
use crate::interfaces::{
    HostReply, HostedTodo, Introduction, ListPresence, ListStanding, Offer, OpenOffer, ProjectRef,
    RunnerWiring,
};
use crate::runtime::{ExecutionRootMode, HostRoom, SessionPlace};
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
    For(String),
    /// Something failed here; asking again can go better.
    Now(String),
}

fn because(reason: &str) -> Declined {
    Declined::For(reason.to_owned())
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
    pub(super) fn offer(&self, project: &ProjectSlug, role: &RoleName, chosen: bool) -> Offer {
        match self.open(project, role, chosen) {
            Ok(offer) => Offer::Open(Box::new(offer)),
            Err(Declined::For(reason)) => Offer::Closed { reason },
            Err(Declined::Now(error)) => {
                tracing::warn!(event = "build_offer_failed", %project, %error);
                let reason = "it cannot take work now; its log holds the reason".into();
                Offer::Closed { reason }
            }
        }
    }

    /// Proof to `asker` of each sign-in at this computer's runtime; none
    /// unless it is a build computer.
    pub(super) fn prove(&self, asker: &MachineId) -> Vec<String> {
        let known = || -> Result<Vec<String>, Declined> {
            self.designated()?;
            let me = machine::machine_id(&self.home)?;
            let admitted = self.current.get();
            let global = admitted.global();
            let sessions = Sessions::new(&self.home, global, &self.env, &self.wiring.runtimes);
            let sign_ins = sessions.adapter()?.sign_ins(&self.home)?;
            Ok(sign_ins
                .iter()
                .map(|sign_in| proof(sign_in, asker, &me))
                .collect())
        };
        known().unwrap_or_else(|declined| {
            if let Declined::Now(error) = declined {
                tracing::warn!(event = "build_computer_unproven", %asker, %error);
            }
            Vec::new()
        })
    }

    /// What this computer says of itself.
    pub(super) fn introduce(&self) -> Introduction {
        let admitted = self.current.get();
        Introduction {
            name: self.name(),
            build_computer: admitted.global().runner_build_computer().unwrap_or(false),
            projects: [],
        }
    }

    /// This computer's name in the runtime.
    fn name(&self) -> Option<String> {
        let admitted = self.current.get();
        let sessions = Sessions::new(
            &self.home,
            admitted.global(),
            &self.env,
            &self.wiring.runtimes,
        );
        let environment = sessions.adapter().ok()?.environment(&self.home).ok()?;
        environment.label
    }

    /// What this computer says of a project's todos, of which it `has` this
    /// much.
    pub(super) fn lists(&self, has: ListPresence) -> ListStanding {
        let admitted = self.current.get();
        let global = admitted.global();
        ListStanding {
            name: self.name(),
            serves: !global.runner_build_computer().unwrap_or(true)
                && !global.receives_only(&self.home),
            has,
        }
    }

    fn open(
        &self,
        project: &ProjectSlug,
        role: &RoleName,
        chosen: bool,
    ) -> Result<OpenOffer, Declined> {
        let config = self.checkout(project)?;
        let sessions = Sessions::new(&self.home, &config, &self.env, &self.wiring.runtimes);
        let adapter = sessions.adapter()?;
        let root = config.project_root().ok_or(because(NO_CODE))?;
        let state = RunnerState::new(&self.home);
        let room = match adapter.room(&self.home) {
            Err(_) if chosen => HostRoom {
                strains: Vec::new(),
                idle_cores: 0.0,
            },
            read => read?,
        };
        if !chosen && (!room.strains.is_empty() || !disk_admits(&self.home, &state, &config)) {
            return Err(because("it has no room for more work now"));
        }
        let (Some(work), Some(workflow)) = (&self.wiring.work, &self.wiring.workflow) else {
            return Err(because("it records no todos"));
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
            .ok_or(because("the runtime there does not have the project"))?;
        let selection = crate::agents::select(
            &self.home,
            &config.agents()?.select(Some(role.as_str()), None)?,
            adapter.last_snapshot().as_ref().map(|seen| &seen.snapshot),
            Timestamp::now(),
        )?;
        let environment = adapter.environment(&self.home)?;
        Ok(OpenOffer {
            name: environment.label,
            place: SessionPlace {
                environment: environment.id,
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
                .ok_or(because("this computer records no todos"))?;
            let root = config.project_root().ok_or(because(NO_CODE))?;
            // The base home chose may be newer than what this checkout holds.
            git::run_remote(root, ["fetch", "--quiet", "--prune", "origin"])?;
            Ok(work.placements.host(from, hosted)?)
        };
        match kept() {
            Ok(()) => {
                tracing::info!(event = "todo_hosted", project = %hosted.project, todo = %hosted.slug);
                HostReply::Hosted
            }
            Err(Declined::For(reason)) => HostReply::Refused { reason },
            Err(Declined::Now(error)) => {
                tracing::warn!(event = "todo_not_hosted", project = %hosted.project, todo = %hosted.slug, %error);
                HostReply::Pending
            }
        }
    }

    fn designated(&self) -> Result<(), Declined> {
        if self.current.get().global().runner_build_computer()? {
            return Ok(());
        }
        Err(because("it is not a build computer"))
    }

    /// The configuration of this computer's checkout of `project`, once it
    /// is known to be a build computer.
    fn checkout(&self, project: &ProjectSlug) -> Result<Configuration, Declined> {
        self.designated()?;
        let checkout = PublishedRecord::load(&self.home, project)?
            .ok_or(because(NO_CODE))?
            .checkout;
        Ok(Configuration::load(&self.home, Some(&checkout))?)
    }
}

const NO_CODE: &str = "it does not have the project's code";
