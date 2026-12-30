//! What a build computer tells a home computer that wants to run a todo on
//! it (`project/instrukt/spec/feature/runner/build-computers`): whether it
//! takes work of a project and as what, and that a todo runs here from now
//! on. The home computer starts the session itself, through the runtime.

use std::path::PathBuf;

use instrukt_core::config::{Configuration, Current, Env};
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName};
use instrukt_core::machine::{self, MachineId};
use instrukt_core::publication::PublishedRecord;
use jiff::Timestamp;

use crate::active_todos;
use crate::build_computers::proof;
use crate::build_readiness::{self, Verdict};
use crate::host_resources::disk_admits;
use crate::interfaces::{
    HostReply, HostedTodo, Introduction, ListPresence, ListStanding, Offer, OpenOffer,
    ProjectReadiness, ProjectRef, RunnerWiring, UNLIMITED_PLACES,
};
use crate::runtime::{ExecutionRootMode, HostPressure, HostRoom, SessionPlace};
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
    pub(super) fn offer(
        &self,
        project: &ProjectSlug,
        role: &RoleName,
        repository: Option<&str>,
        chosen: bool,
    ) -> Offer {
        // A person's choice stands above what this computer would decline
        // by itself; it is told, though.
        let caution = match self.ready(project, repository) {
            Err(Declined::For(reason)) if chosen => Some(reason),
            Ok(()) => None,
            Err(declined) => return self.closed(project, declined),
        };
        match self.open(project, role, chosen) {
            Ok(mut offer) => {
                offer.caution = caution;
                Offer::Open(Box::new(offer))
            }
            Err(declined) => self.closed(project, declined),
        }
    }

    fn closed(&self, project: &ProjectSlug, declined: Declined) -> Offer {
        let reason = match declined {
            Declined::For(reason) => reason,
            Declined::Now(error) => {
                tracing::warn!(event = "build_offer_failed", %project, %error);
                "it cannot take work now; its log holds the reason".into()
            }
        };
        Offer::Closed { reason }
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
        let global = admitted.global();
        let build_computer = global.runner_build_computer().unwrap_or(false);
        let known = if build_computer {
            build_readiness::all(&self.home).unwrap_or_else(|error| {
                tracing::warn!(event = "build_readiness_unreadable", %error);
                Vec::new()
            })
        } else {
            Vec::new()
        };
        Introduction {
            name: self.name(),
            build_computer,
            projects: known
                .into_iter()
                .map(|standing| self.told(standing))
                .collect(),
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

    fn told(&self, standing: build_readiness::Standing) -> ProjectReadiness {
        let current = self
            .code(&standing.project)
            .map_err(|_| ())
            .and_then(|(root, reference)| standing.is_current(&root, &reference).map_err(|_| ()));
        let reason = match standing.verdict {
            Verdict::Checking => Some("it is being made ready".to_owned()),
            Verdict::NotReady { reason } => Some(reason),
            Verdict::Ready if current == Ok(true) => None,
            Verdict::Ready => Some("the project's needs changed since the last check".to_owned()),
        };
        ProjectReadiness {
            project: standing.project,
            ready: reason.is_none(),
            reason,
        }
    }

    /// This computer's checkout of `project`, and what its code is there.
    fn code(&self, project: &ProjectSlug) -> Result<(PathBuf, String), Declined> {
        let checkout = PublishedRecord::load(&self.home, project)?
            .ok_or_else(|| because(NO_CODE))?
            .checkout;
        let branch = instrukt_core::github::default_branch(&checkout)?;
        Ok((checkout, format!("origin/{branch}")))
    }

    /// Whether an agent found that this computer can do the project's work.
    /// Without a result that still holds, one is asked for.
    fn ready(&self, project: &ProjectSlug, repository: Option<&str>) -> Result<(), Declined> {
        self.designated()?;
        let code = match self.code(project) {
            Ok(code) => Some(code),
            Err(Declined::For(_)) => None,
            Err(now) => return Err(now),
        };
        let code = code
            .as_ref()
            .map(|(root, reference)| (root.as_path(), reference.as_str()));
        let now = Timestamp::now();
        match build_readiness::current(&self.home, project, code, now)? {
            Some(Verdict::Ready) => Ok(()),
            Some(Verdict::NotReady { reason }) => Err(Declined::For(format!(
                "it is not ready for this project: {reason}"
            ))),
            Some(Verdict::Checking) => Err(because("it is being made ready for this project")),
            None => {
                build_readiness::request(
                    &self.home,
                    project,
                    repository,
                    "a todo of the project came up",
                    now,
                )?;
                Err(because("it is being made ready for this project"))
            }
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
                pressure: HostPressure::default(),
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
        let places = match config.runner_max_active_todos()? {
            Some(limit) => {
                let own = ProjectRef {
                    slug: project.clone(),
                    root: root.to_path_buf(),
                };
                let running = active_todos::count(&state, work, workflow.as_ref(), &own, None)?;
                usize::try_from(limit.get())
                    .unwrap_or(usize::MAX)
                    .saturating_sub(running)
            }
            None => UNLIMITED_PLACES,
        };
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
            caution: None,
            place: SessionPlace {
                environment: environment.id,
                project: there,
            },
            selection: adapter.native_selection(&selection),
            idle_cores: room.idle_cores,
            places,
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
