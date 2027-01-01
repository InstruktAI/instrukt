//! What a build computer tells a home computer that wants to run a todo on
//! it (`project/instrukt/spec/feature/runner/build-computers`): whether it
//! takes work of a project and as what, and that a todo runs here from now
//! on. The home computer starts the session itself, through the runtime.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use instrukt_core::config::{Configuration, Current, Env};
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName};
use instrukt_core::machine::{self, MachineId};
use instrukt_core::publication::{self, PublishedRecord, SyncOutcome, SyncRequest};
use jiff::{SignedDuration, Timestamp};

use crate::active_todos;
use crate::build_computers::proof;
use crate::host_resources::disk_admits;
use crate::interfaces::{
    AdhocTurnNotice, AdhocTurnReply, HostReply, HostedTodo, Introduction, ListPresence,
    ListStanding, Offer, OpenOffer, ProjectFetchState, ProjectFetchStatus, ProjectRef,
    RunnerWiring, UNLIMITED_PLACES,
};
use crate::runtime::{ExecutionRootMode, HostPressure, HostRoom, SessionPlace};
use crate::sessions::Sessions;
use crate::state::RunnerState;

const RETRY_AFTER: SignedDuration = SignedDuration::from_mins(15);

enum FetchRecord {
    Fetching,
    Failed { reason: String, at: Timestamp },
}

/// What this computer needs to answer for itself.
pub(super) struct Hosting {
    home: Home,
    env: Env,
    current: Current,
    wiring: RunnerWiring,
    stop: Arc<AtomicBool>,
    fetches: Arc<Mutex<BTreeMap<ProjectSlug, FetchRecord>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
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
    pub(super) fn new(
        home: &Home,
        env: &Env,
        current: &Current,
        wiring: &RunnerWiring,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            home: home.clone(),
            env: env.clone(),
            current: current.clone(),
            wiring: wiring.clone(),
            stop,
            fetches: Arc::default(),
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
        match self.open(project, role, repository, chosen) {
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
        let build_computer = admitted.global().runner_build_computer().unwrap_or(false);
        let fetches = if build_computer {
            let mut map = lock(&self.fetches);
            map.retain(|slug, _| {
                PublishedRecord::load(&self.home, slug)
                    .ok()
                    .flatten()
                    .is_none()
            });
            map.iter()
                .map(|(project, record)| ProjectFetchStatus {
                    project: project.clone(),
                    state: match record {
                        FetchRecord::Fetching => ProjectFetchState::Fetching,
                        FetchRecord::Failed { reason, .. } => ProjectFetchState::Failed {
                            reason: reason.clone(),
                        },
                    },
                })
                .collect()
        } else {
            Vec::new()
        };
        Introduction {
            name: self.name(),
            build_computer,
            projects: [],
            fetches,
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
        repository: Option<&str>,
        chosen: bool,
    ) -> Result<OpenOffer, Declined> {
        self.designated()?;
        let Some(record) = PublishedRecord::load(&self.home, project)? else {
            let repo = repository.ok_or(because(NO_CODE))?;
            return Err(Declined::For(self.ensure_fetched(project, repo)));
        };
        lock(&self.fetches).remove(project);
        let config = Configuration::load(&self.home, Some(&record.checkout))?;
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
            place: SessionPlace {
                environment: environment.id,
                project: there,
            },
            selection: adapter.native_selection(&selection),
            idle_cores: room.idle_cores,
            places,
        })
    }

    fn ensure_fetched(&self, project: &ProjectSlug, repository: &str) -> String {
        let now = Timestamp::now();
        let mut fetches = lock(&self.fetches);
        match fetches.get(project) {
            Some(FetchRecord::Fetching) => return format!("it is fetching `{project}`"),
            Some(FetchRecord::Failed { reason, at }) if now.duration_since(*at) < RETRY_AFTER => {
                return format!("it could not fetch `{project}`: {reason}");
            }
            _ => {}
        }
        fetches.insert(project.clone(), FetchRecord::Fetching);
        drop(fetches);
        self.spawn_fetch(project.clone(), repository.to_owned());
        format!("it is fetching `{project}`")
    }

    fn spawn_fetch(&self, project: ProjectSlug, repository: String) {
        let home = self.home.clone();
        let env = self.env.clone();
        let current = self.current.clone();
        let wiring = self.wiring.clone();
        let stop = Arc::clone(&self.stop);
        let fetches = Arc::clone(&self.fetches);
        let target = project.clone();
        let spawn = std::thread::Builder::new()
            .name(format!("project-fetch-{project}"))
            .spawn(move || {
                let keep_going = || !stop.load(Ordering::Relaxed);
                let admitted = current.get();
                let sessions = Sessions::new(&home, admitted.global(), &env, &wiring.runtimes);
                let fetched = || -> Result<(), String> {
                    let adapter = sessions.adapter().map_err(|error| error.to_string())?;
                    let Some(cloned) = adapter
                        .ensure_project(&home, &repository, &keep_going)
                        .map_err(|error| error.to_string())?
                    else {
                        return Ok(());
                    };
                    // Publishing takes the project the checkout names, which
                    // would put this one's documents in place of another's.
                    let named = Configuration::load(&home, Some(&cloned.root))
                        .and_then(|config| config.project())
                        .map_err(|error| error.to_string())?;
                    match named {
                        Some(slug) if slug == target => {}
                        Some(slug) => {
                            return Err(format!(
                                "the cloned repository is project `{slug}`, not `{target}`"
                            ));
                        }
                        None => return Err("the cloned repository is no instrukt project".into()),
                    }
                    let published = publication::sync(&SyncRequest {
                        home: &home,
                        cwd: &cloned.root,
                        wiring: &wiring.publication,
                        now: Timestamp::now(),
                    })
                    .map_err(|error| error.error.to_string())?;
                    match published.outcome {
                        SyncOutcome::Refused { refusal, .. } => Err(refusal.to_string()),
                        _ => Ok(()),
                    }
                };
                match fetched() {
                    Ok(()) => {
                        lock(&fetches).remove(&target);
                    }
                    Err(reason) => {
                        tracing::warn!(event = "build_project_fetch_failed", project = %target, %reason);
                        let at = Timestamp::now();
                        lock(&fetches).insert(target, FetchRecord::Failed { reason, at });
                    }
                }
            });
        if let Err(error) = spawn {
            tracing::warn!(event = "project_fetch_spawn_failed", %project, %error);
            lock(&self.fetches).insert(
                project,
                FetchRecord::Failed {
                    reason: error.to_string(),
                    at: Timestamp::now(),
                },
            );
        }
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

    /// Classifies and records an ad hoc turn ending forwarded by the vouched
    /// observing computer `from` when this computer serves the project's home.
    pub(super) fn adhoc_turn_ended(
        &self,
        from: &MachineId,
        notice: &AdhocTurnNotice,
    ) -> AdhocTurnReply {
        crate::fleet_attention::record_adhoc_turn_ended(
            &self.home,
            from.clone(),
            notice,
            &self.wiring,
            Timestamp::now(),
        )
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

#[cfg(test)]
mod tests {
    use instrukt_core::config::{Admitted, GLOBAL_SCHEMA_VERSION};
    use instrukt_core::fsx;

    use super::*;

    #[test]
    fn a_computer_its_developer_did_not_designate_takes_no_todo() {
        let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        fsx::create_dir_all(home.root()).unwrap();
        fsx::write(
            home.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"),
        )
        .unwrap();
        let hosting = Hosting::new(
            &home,
            &Env::default(),
            &Current::new(Admitted::load(&home).unwrap().generation),
            &RunnerWiring::default(),
            Arc::default(),
        );

        let offer = hosting.offer(
            &ProjectSlug::parse("demo").unwrap(),
            &RoleName::parse("todo-owner").unwrap(),
            Some("acme/demo"),
            true,
        );

        let reason = "it is not a build computer".into();
        assert_eq!(offer, Offer::Closed { reason });
        assert!(!hosting.introduce().build_computer);
    }
}
