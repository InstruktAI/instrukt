//! What a build computer tells a home computer that wants to run a todo on
//! it (`project/instrukt/spec/feature/runner/build-computers`): whether it
//! takes work of a project and as what, and that a todo runs here from now
//! on. The home computer starts the session itself, through the runtime.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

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
    HostReply, HostedTodo, Introduction, ListPresence, ListStanding, Offer, OpenOffer,
    ProjectFetchState, ProjectFetchStatus, ProjectRef, RunnerWiring,
};
use crate::runtime::{ExecutionRootMode, HostRoom, ProjectFetch, SessionPlace};
use crate::sessions::Sessions;
use crate::state::RunnerState;

/// Cooldown for failures T3 does not track (synchronous refusals or sync errors).
const LOCAL_RETRY_AFTER: SignedDuration = SignedDuration::from_mins(15);
const MAX_REASON_CHARS: usize = 240;

struct FetchTrack {
    repository: String,
    state: ProjectFetchState,
    publishing: bool,
    local_failed_at: Option<Timestamp>,
}

/// What this computer needs to answer for itself.
pub(super) struct Hosting {
    home: Home,
    env: Env,
    current: Current,
    wiring: RunnerWiring,
    fetches: Arc<Mutex<BTreeMap<ProjectSlug, FetchTrack>>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl Drop for Hosting {
    fn drop(&mut self) {
        let handles = std::mem::take(&mut *lock(&self.workers));
        for handle in handles {
            if let Err(error) = handle.join() {
                tracing::warn!(event = "project_publish_worker_panicked", ?error);
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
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
            fetches: Arc::default(),
            workers: Mutex::default(),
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
            self.fetch_standings()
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

    fn fetch_standings(&self) -> Vec<ProjectFetchStatus> {
        let tracked: Vec<_> = lock(&self.fetches)
            .iter()
            .map(|(slug, entry)| {
                let refresh =
                    matches!(entry.state, ProjectFetchState::Fetching) && !entry.publishing;
                (slug.clone(), entry.repository.clone(), refresh)
            })
            .collect();
        for (project, repo, refresh) in tracked {
            if PublishedRecord::load(&self.home, &project)
                .ok()
                .flatten()
                .is_some()
            {
                lock(&self.fetches).remove(&project);
            } else if refresh {
                let _ = self.ensure_fetched(&project, &repo);
            }
        }
        lock(&self.fetches)
            .iter()
            .map(|(project, entry)| ProjectFetchStatus {
                project: project.clone(),
                state: entry.state.clone(),
            })
            .collect()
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
            let Some(repo) = repository else {
                return Err(because(NO_CODE));
            };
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

    fn ensure_fetched(&self, project: &ProjectSlug, repository: &str) -> String {
        let now = Timestamp::now();
        if let Some(entry) = lock(&self.fetches).get(project) {
            if entry.publishing {
                return format!("it is fetching `{project}`");
            }
            if let ProjectFetchState::Failed { reason } = &entry.state
                && entry
                    .local_failed_at
                    .is_some_and(|at| now.duration_since(at) < LOCAL_RETRY_AFTER)
            {
                return format!("it could not fetch `{project}`: {reason}");
            }
        }

        let admitted = self.current.get();
        let sessions = Sessions::new(
            &self.home,
            admitted.global(),
            &self.env,
            &self.wiring.runtimes,
        );
        let checked = sessions
            .adapter()
            .map_err(|e| e.to_string())
            .and_then(|adapter| {
                adapter
                    .ensure_project(&self.home, repository, now)
                    .map_err(|e| e.to_string())
            });
        match checked {
            Ok(ProjectFetch::Fetching { .. }) => {
                self.record_fetch(
                    project,
                    repository,
                    ProjectFetchState::Fetching,
                    false,
                    None,
                );
                format!("it is fetching `{project}`")
            }
            Ok(ProjectFetch::Failed { reason, ended_at }) => {
                let reason = git::redact_url_credentials(&reason, MAX_REASON_CHARS);
                self.record_fetch(
                    project,
                    repository,
                    ProjectFetchState::Failed {
                        reason: reason.clone(),
                    },
                    false,
                    ended_at.is_none().then_some(now),
                );
                format!("it could not fetch `{project}`: {reason}")
            }
            Ok(ProjectFetch::Ready { root, .. }) => {
                self.record_fetch(project, repository, ProjectFetchState::Fetching, true, None);
                self.spawn_publish(project.clone(), root);
                format!("it is fetching `{project}`")
            }
            Err(error) => {
                tracing::warn!(event = "build_project_fetch_failed", %project, %error);
                let reason = git::redact_url_credentials(&error, MAX_REASON_CHARS);
                self.record_fetch(
                    project,
                    repository,
                    ProjectFetchState::Failed {
                        reason: reason.clone(),
                    },
                    false,
                    Some(now),
                );
                format!("it could not fetch `{project}`: {reason}")
            }
        }
    }

    fn record_fetch(
        &self,
        project: &ProjectSlug,
        repository: &str,
        state: ProjectFetchState,
        publishing: bool,
        local_failed_at: Option<Timestamp>,
    ) {
        lock(&self.fetches).insert(
            project.clone(),
            FetchTrack {
                repository: repository.to_owned(),
                state,
                publishing,
                local_failed_at,
            },
        );
    }

    fn spawn_publish(&self, project: ProjectSlug, root: PathBuf) {
        let home = self.home.clone();
        let wiring = self.wiring.publication.clone();
        let fetches = Arc::clone(&self.fetches);
        let target = project.clone();
        match std::thread::Builder::new()
            .name(format!("project-publish-{project}"))
            .spawn(move || {
                let failed = match publication::sync(&SyncRequest {
                    home: &home,
                    cwd: &root,
                    wiring: &wiring,
                    now: Timestamp::now(),
                }) {
                    Ok(report) => match report.outcome {
                        SyncOutcome::Published { project: slug, .. }
                        | SyncOutcome::Unchanged { project: slug, .. }
                            if slug == target =>
                        {
                            tracing::info!(event = "build_project_published", project = %target);
                            lock(&fetches).remove(&target);
                            return;
                        }
                        SyncOutcome::Published { project: slug, .. }
                        | SyncOutcome::Unchanged { project: slug, .. } => {
                            format!("the cloned repository is project `{slug}`, not `{target}`")
                        }
                        SyncOutcome::Refused { refusal, .. } => {
                            git::redact_url_credentials(&refusal.to_string(), MAX_REASON_CHARS)
                        }
                    },
                    Err(error) => {
                        git::redact_url_credentials(&error.error.to_string(), MAX_REASON_CHARS)
                    }
                };
                tracing::warn!(event = "build_project_publish_failed", project = %target, reason = %failed);
                if let Some(entry) = lock(&fetches).get_mut(&target) {
                    entry.state = ProjectFetchState::Failed { reason: failed };
                    entry.publishing = false;
                    entry.local_failed_at = Some(Timestamp::now());
                }
            }) {
            Ok(handle) => {
                let mut workers = lock(&self.workers);
                workers.retain(|worker| !worker.is_finished());
                workers.push(handle);
            }
            Err(error) => {
                tracing::warn!(event = "project_publish_spawn_failed", %project, %error);
                if let Some(entry) = lock(&self.fetches).get_mut(&project) {
                    entry.publishing = false;
                }
            }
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
