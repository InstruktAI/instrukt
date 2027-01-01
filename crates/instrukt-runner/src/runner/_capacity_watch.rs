//! The runtime's report of runs that end on their quota (`agent-selection`,
//! "An account that runs out") and of eligible ad hoc agent turns that finish
//! (`fleet-attention`, "Ad hoc turn endings"), kept by the runner on a thread
//! of its own. Quota reports are recorded and announced at once; ad hoc turn
//! endings are classified against governed session stores and delivered to the
//! project's home computer. A report that breaks off is started again on the
//! runner's next wake, and its failure file lives until it reports again.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use instrukt_core::config::{Current, HomeOwner, home_owner};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RunId, SessionRef};
use instrukt_core::machine;
use instrukt_core::todo_lists::Keeper;
use jiff::{SignedDuration, Timestamp};

use crate::fleet_attention::{
    SessionOwnership, classify_session_ownership, is_company_repository, record_adhoc_turn_ended,
};
use crate::interfaces::{AdhocTurnNotice, AdhocTurnReply, HistoryScope, RunnerWiring};
use crate::runtime::{
    CapacityOutcome, CapacityReport, EndedTurn, ExecutionRootMode, Presence, RuntimeAdapter,
};
use crate::sessions::SessionsError;
use crate::state::RunnerState;

/// The worker's name in its failure file and `instrukt events status`.
const NAME: &str = "quota-watch";

/// Avoids running two identical startup catch-up passes back-to-back when the
/// watch's initial `Watching { gap: true }` and the runner's first wake arrive
/// together.
const REDUNDANT_SWEEP_WINDOW: SignedDuration = SignedDuration::from_secs(5);

#[derive(Clone)]
struct PendingTurn {
    project: ProjectSlug,
    ended: EndedTurn,
}

#[derive(Clone)]
struct ProjectEntry {
    slug: ProjectSlug,
    checkout: PathBuf,
    todos_enabled: bool,
}

#[derive(Default)]
struct AdhocState {
    /// Cached mapping from runtime native `project_id` to admitted ordinary
    /// project slug (`None` when two published projects ambiguously share one).
    project_map: BTreeMap<String, Option<ProjectSlug>>,
    /// The `(slug, checkout)` list the current `project_map` was built from.
    mapped_projects: Vec<(ProjectSlug, PathBuf)>,
    /// Unconfirmed eligible turn endings retained for retry on subsequent
    /// runner wakes (unreachable home or in-flight unbound manual reservation).
    pending_turns: BTreeMap<(SessionRef, RunId), PendingTurn>,
    /// Set when a gap occurred or a catch-up pass had an error on any project.
    catch_up_owed: bool,
    /// A safety sweep ran since the last reconciliation began.
    sweep_owed: bool,
    /// When the last clean catch-up completed with no errors and no pending
    /// turns, and its coverage was recorded.
    last_clean_catch_up: Option<Timestamp>,
}

enum DeliveryOutcome {
    Confirmed,
    RetainPending,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What the watch records with.
struct Recorder {
    home: Home,
    adapter: Arc<dyn RuntimeAdapter>,
    current: Current,
    wiring: RunnerWiring,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    /// When this watch started: the coverage floor until one is recorded.
    started: Timestamp,
    adhoc: Mutex<AdhocState>,
    catch_up_lock: Mutex<()>,
}

impl Recorder {
    fn exhausted(&self, session: &SessionRef, outcome: &CapacityOutcome) {
        let now = (self.clock)();
        let runtime = self.adapter.runtime_name();
        match crate::agents::record_capacity(&self.home, runtime, session, outcome, now) {
            Ok(_) => crate::transport::announce(&self.home, now),
            Err(error) => {
                tracing::warn!(event = "quota_watch_unrecorded", %session, %error);
            }
        }
    }

    /// Runs that ended while nothing was reported: each session that drives a
    /// todo is read once. Every other session is read where it is delivered to.
    fn catch_up_quota(&self) {
        let sessions = match self
            .wiring
            .work
            .as_ref()
            .map(|w| w.bindings.role_sessions())
        {
            Some(Ok(sessions)) => sessions,
            Some(Err(error)) => {
                tracing::warn!(event = "quota_watch_sessions_unread", %error);
                return;
            }
            None => return,
        };
        let now = (self.clock)();
        for held in sessions {
            if held.session.runtime.as_str() == self.adapter.runtime_name()
                && let Err(error) = self.read(&held.session, now)
            {
                tracing::warn!(event = "quota_watch_session_unread", session = %held.session, %error);
            }
        }
        crate::transport::announce(&self.home, now);
    }

    fn read(&self, session: &SessionRef, now: Timestamp) -> Result<(), SessionsError> {
        crate::agents::observe_capacity(&self.home, self.adapter.as_ref(), session, now)?;
        Ok(())
    }

    /// Whether this home may observe and emit ad hoc turn endings: ordinary
    /// operator homes only, never company homes or guest VMs.
    fn adhoc_allowed(&self) -> bool {
        if !matches!(home_owner(&self.home), Ok(HomeOwner::Operator)) {
            return false;
        }
        if self
            .current
            .get()
            .global()
            .installation_guest()
            .unwrap_or(true)
        {
            return false;
        }
        if let Some(company) = self.wiring.company.as_deref()
            && matches!(
                company.history_scope(&self.home),
                Ok(HistoryScope::Company(_))
            )
        {
            return false;
        }
        true
    }

    /// Ordinary (non-company) published projects admitted on this computer.
    fn ordinary_projects(&self) -> Vec<ProjectEntry> {
        self.current
            .get()
            .projects()
            .iter()
            .filter(|project| !is_company_repository(&project.config))
            .map(|project| ProjectEntry {
                slug: project.slug.clone(),
                checkout: project.checkout.clone(),
                todos_enabled: project.todos,
            })
            .collect()
    }

    /// Resolves a runtime native `project_id` to its unique admitted ordinary
    /// project slug via `execution_root(Check)`. Refreshes when admitted
    /// projects change or on an uncached id, and returns `None` for unknown or
    /// ambiguous mappings.
    fn resolve_project(&self, project_id: &str) -> Option<ProjectEntry> {
        let projects = self.ordinary_projects();
        let current_list: Vec<(ProjectSlug, PathBuf)> = projects
            .iter()
            .map(|p| (p.slug.clone(), p.checkout.clone()))
            .collect();
        let needs_refresh = {
            let state = lock(&self.adhoc);
            state.mapped_projects != current_list || !state.project_map.contains_key(project_id)
        };
        if needs_refresh {
            let mut map: BTreeMap<String, Option<ProjectSlug>> = BTreeMap::new();
            for project in &projects {
                match self
                    .adapter
                    .execution_root(&project.checkout, ExecutionRootMode::Check)
                {
                    Ok(status) => {
                        if let Some(id) = status.project_id {
                            match map.get_mut(&id) {
                                Some(slot) => {
                                    if slot.as_ref() != Some(&project.slug) {
                                        tracing::warn!(
                                            event = "adhoc_turn_ambiguous_project_id",
                                            project_id = %id,
                                            project = %project.slug
                                        );
                                        *slot = None;
                                    }
                                }
                                None => {
                                    map.insert(id, Some(project.slug.clone()));
                                }
                            }
                        }
                    }
                    Err(error) => {
                        tracing::debug!(
                            event = "adhoc_turn_project_root_unread",
                            project = %project.slug,
                            %error
                        );
                    }
                }
            }
            let mut state = lock(&self.adhoc);
            state.project_map = map;
            state.mapped_projects = current_list;
        }
        let slug = lock(&self.adhoc).project_map.get(project_id)?.clone()?;
        projects.into_iter().find(|p| p.slug == slug)
    }

    /// Handles one live `CapacityReport::TurnEnded` notification.
    fn turn_ended(&self, ended: &EndedTurn) {
        if ended.delegated_child || ended.non_present || !self.adhoc_allowed() {
            return;
        }
        let Some(completed_at) = ended.completed_at else {
            return;
        };
        let state = RunnerState::new(&self.home);
        let now = (self.clock)();
        let coverage = match crate::ticks::init_adhoc_turns_at(&state, self.started) {
            Ok(ts) => ts,
            Err(error) => {
                tracing::warn!(event = "adhoc_turn_coverage_unread", %error);
                return;
            }
        };
        if completed_at < coverage {
            return;
        }
        let Some(project_id) = ended.project_id.as_deref().filter(|s| !s.is_empty()) else {
            return;
        };
        let Some(project) = self.resolve_project(project_id) else {
            return;
        };
        let key = (ended.session.clone(), ended.turn.clone());
        match self.deliver_adhoc_turn(&project, ended, now) {
            DeliveryOutcome::Confirmed => {
                lock(&self.adhoc).pending_turns.remove(&key);
            }
            DeliveryOutcome::RetainPending => {
                lock(&self.adhoc).pending_turns.insert(
                    key,
                    PendingTurn {
                        project: project.slug,
                        ended: ended.clone(),
                    },
                );
            }
        }
    }

    /// Classifies and delivers one observed ad hoc turn ending locally (when
    /// this computer keeps the project) or to its home computer over the
    /// vouched peer channel.
    fn deliver_adhoc_turn(
        &self,
        project: &ProjectEntry,
        ended: &EndedTurn,
        now: Timestamp,
    ) -> DeliveryOutcome {
        let state = RunnerState::new(&self.home);
        match classify_session_ownership(
            &self.home,
            &state,
            &project.slug,
            &ended.session,
            self.wiring.work.as_ref().map(|w| w.bindings.as_ref()),
            self.wiring.company.as_deref(),
            project.todos_enabled,
        ) {
            SessionOwnership::Governed => return DeliveryOutcome::Confirmed,
            SessionOwnership::Pending => return DeliveryOutcome::RetainPending,
            SessionOwnership::AdHoc => {}
        }

        let keeper = match self.resolve_keeper(&project.slug) {
            Some(keeper) => keeper,
            None => return DeliveryOutcome::RetainPending,
        };

        let env_info = self.adapter.environment(&self.home).ok();
        let notice = AdhocTurnNotice {
            project: project.slug.clone(),
            environment: env_info.as_ref().map(|e| e.id.clone()),
            computer_name: env_info.and_then(|e| e.label),
            session: ended.session.clone(),
            turn: ended.turn.clone(),
        };

        match keeper {
            Keeper::Here => {
                let Ok(me) = machine::machine_id(&self.home) else {
                    return DeliveryOutcome::RetainPending;
                };
                match record_adhoc_turn_ended(&self.home, me, &notice, &self.wiring, now) {
                    AdhocTurnReply::Accepted
                    | AdhocTurnReply::Duplicate
                    | AdhocTurnReply::Governed => DeliveryOutcome::Confirmed,
                    AdhocTurnReply::Refused { reason } => {
                        tracing::debug!(
                            event = "adhoc_turn_local_refused",
                            project = %project.slug,
                            session = %ended.session,
                            %reason
                        );
                        // Retain pending rather than discarding as confirmed: if the
                        // project was unpublished or became a company repo, the next
                        // retry drops it; if keeper changed to another home, retry
                        // routes it there.
                        DeliveryOutcome::RetainPending
                    }
                    AdhocTurnReply::Pending => DeliveryOutcome::RetainPending,
                }
            }
            Keeper::At(home_id) => {
                match crate::build_computers::report_adhoc_turn(&self.home, now, &home_id, &notice)
                {
                    Ok(Some(
                        AdhocTurnReply::Accepted
                        | AdhocTurnReply::Duplicate
                        | AdhocTurnReply::Governed,
                    )) => DeliveryOutcome::Confirmed,
                    Ok(Some(AdhocTurnReply::Refused { reason })) => {
                        tracing::warn!(
                            event = "adhoc_turn_remote_refused",
                            project = %project.slug,
                            home = %home_id,
                            session = %ended.session,
                            %reason
                        );
                        DeliveryOutcome::Confirmed
                    }
                    Ok(Some(AdhocTurnReply::Pending)) | Ok(None) => DeliveryOutcome::RetainPending,
                    Err(error) => {
                        tracing::debug!(
                            event = "adhoc_turn_remote_unreached",
                            project = %project.slug,
                            home = %home_id,
                            session = %ended.session,
                            %error
                        );
                        DeliveryOutcome::RetainPending
                    }
                }
            }
        }
    }

    fn resolve_keeper(&self, project: &ProjectSlug) -> Option<Keeper> {
        if let Some(work) = self.wiring.work.as_ref() {
            return match work.bindings.project_keeper(project) {
                Ok(keeper) => Some(keeper),
                Err(error) => {
                    tracing::debug!(
                        event = "adhoc_turn_keeper_undecided",
                        %project,
                        %error
                    );
                    None
                }
            };
        }
        let build_computer = self
            .current
            .get()
            .global()
            .runner_build_computer()
            .unwrap_or(false);
        if !build_computer {
            return Some(Keeper::Here);
        }
        instrukt_core::todo_lists::known(&self.home, project)
            .ok()
            .flatten()
    }

    /// Retries any unconfirmed ad hoc turn endings without running a full
    /// project thread scan.
    fn retry_pending_adhoc_turns(&self) {
        if !self.adhoc_allowed() {
            return;
        }
        let _guard = lock(&self.catch_up_lock);
        let pending: Vec<((SessionRef, RunId), PendingTurn)> = lock(&self.adhoc)
            .pending_turns
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if pending.is_empty() {
            return;
        }
        let projects = self.ordinary_projects();
        let now = (self.clock)();
        let mut confirmed = Vec::new();
        for (key, item) in pending {
            let Some(project) = projects.iter().find(|p| p.slug == item.project) else {
                confirmed.push(key);
                continue;
            };
            if matches!(
                self.deliver_adhoc_turn(project, &item.ended, now),
                DeliveryOutcome::Confirmed
            ) {
                confirmed.push(key);
            }
        }
        let mut state = lock(&self.adhoc);
        for key in confirmed {
            state.pending_turns.remove(&key);
        }
    }

    /// Reconciles retained ad hoc turns since `wakeups.adhoc_turns_at` across
    /// all admitted ordinary projects and retries pending turns. Advances
    /// `wakeups.adhoc_turns_at` only when every project scan succeeded and no
    /// pending turns remain.
    fn catch_up_adhoc_turns(&self) {
        if !self.adhoc_allowed() {
            return;
        }
        let _guard = lock(&self.catch_up_lock);
        let scan_started = (self.clock)();
        let db = RunnerState::new(&self.home);
        let coverage = match crate::ticks::init_adhoc_turns_at(&db, self.started) {
            Ok(ts) => ts,
            Err(error) => {
                tracing::warn!(event = "adhoc_turn_coverage_unread", %error);
                lock(&self.adhoc).catch_up_owed = true;
                return;
            }
        };

        let projects = self.ordinary_projects();
        let mut all_scanned = true;

        // First retry any previously retained pending turns.
        let pending: Vec<((SessionRef, RunId), PendingTurn)> = lock(&self.adhoc)
            .pending_turns
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut confirmed_keys = Vec::new();
        for (key, item) in pending {
            let Some(project) = projects.iter().find(|p| p.slug == item.project) else {
                confirmed_keys.push(key);
                continue;
            };
            if matches!(
                self.deliver_adhoc_turn(project, &item.ended, (self.clock)()),
                DeliveryOutcome::Confirmed
            ) {
                confirmed_keys.push(key);
            }
        }
        if !confirmed_keys.is_empty() {
            let mut state = lock(&self.adhoc);
            for key in confirmed_keys {
                state.pending_turns.remove(&key);
            }
        }

        for project in &projects {
            let threads = match self.adapter.list(&project.checkout) {
                Ok(threads) => threads,
                Err(error) => {
                    tracing::debug!(
                        event = "adhoc_turn_catchup_list_failed",
                        project = %project.slug,
                        %error
                    );
                    all_scanned = false;
                    continue;
                }
            };
            for thread in threads {
                if thread.presence() != Presence::Present {
                    continue;
                }
                if thread
                    .activity
                    .as_ref()
                    .is_some_and(|activity| activity.at < coverage)
                {
                    continue;
                }
                // Skip locally governed sessions without issuing a projection read.
                if matches!(
                    classify_session_ownership(
                        &self.home,
                        &db,
                        &project.slug,
                        &thread.session,
                        self.wiring.work.as_ref().map(|w| w.bindings.as_ref()),
                        self.wiring.company.as_deref(),
                        project.todos_enabled,
                    ),
                    SessionOwnership::Governed
                ) {
                    continue;
                }
                let turns = match self.adapter.ended_turns(&thread.session) {
                    Ok(turns) => turns,
                    Err(error) => {
                        tracing::debug!(
                            event = "adhoc_turn_catchup_projection_failed",
                            project = %project.slug,
                            session = %thread.session,
                            %error
                        );
                        all_scanned = false;
                        continue;
                    }
                };
                for ended in turns {
                    if ended.delegated_child || ended.non_present {
                        continue;
                    }
                    let Some(completed_at) = ended.completed_at else {
                        continue;
                    };
                    if completed_at < coverage {
                        continue;
                    }
                    let key = (ended.session.clone(), ended.turn.clone());
                    match self.deliver_adhoc_turn(project, &ended, (self.clock)()) {
                        DeliveryOutcome::Confirmed => {
                            lock(&self.adhoc).pending_turns.remove(&key);
                        }
                        DeliveryOutcome::RetainPending => {
                            lock(&self.adhoc).pending_turns.insert(
                                key,
                                PendingTurn {
                                    project: project.slug.clone(),
                                    ended,
                                },
                            );
                        }
                    }
                }
            }
        }

        let clean = {
            let mut state = lock(&self.adhoc);
            state.catch_up_owed = !all_scanned;
            all_scanned && state.pending_turns.is_empty()
        };
        if !clean {
            return;
        }
        match crate::ticks::record_adhoc_turns_at(&db, scan_started) {
            Ok(true) => lock(&self.adhoc).last_clean_catch_up = Some((self.clock)()),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(event = "adhoc_turn_coverage_unrecorded", %error);
            }
        }
    }

    /// Reconciles pending turns and periodic/owed catch-up on a runner wake.
    fn reconcile_adhoc_turns(&self) {
        let sweep = std::mem::take(&mut lock(&self.adhoc).sweep_owed);
        if !self.adhoc_allowed() {
            return;
        }
        let now = (self.clock)();
        let (run_catch_up, run_retry) = {
            let state = lock(&self.adhoc);
            let recently_clean = state.last_clean_catch_up.is_some_and(|at| {
                !state.catch_up_owed
                    && state.pending_turns.is_empty()
                    && now.duration_since(at) < REDUNDANT_SWEEP_WINDOW
            });
            let catch_up = state.catch_up_owed || (sweep && !recently_clean);
            let retry = !catch_up && !state.pending_turns.is_empty();
            (catch_up, retry)
        };
        if run_catch_up {
            self.catch_up_adhoc_turns();
        } else if run_retry {
            self.retry_pending_adhoc_turns();
        }
    }
}

/// The runner's watch thread.
pub(super) struct Worker {
    recorder: Arc<Recorder>,
    wake: Option<SyncSender<()>>,
    stop: Arc<dyn Fn() + Send + Sync>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    /// Starts the thread; `None` when the runtime reports nothing.
    pub(super) fn start(
        home: &Home,
        adapter: Arc<dyn RuntimeAdapter>,
        current: Current,
        wiring: RunnerWiring,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> std::io::Result<Option<Self>> {
        let Some(mut watch) = adapter.capacity_watch() else {
            return Ok(None);
        };
        let stopped = Arc::new(AtomicBool::new(false));
        let stop: Arc<dyn Fn() + Send + Sync> = {
            let (stopped, stopper, home) = (Arc::clone(&stopped), watch.stopper(), home.clone());
            Arc::new(move || {
                stopped.store(true, Ordering::SeqCst);
                stopper();
                crate::state::worker_state(&home, NAME, None);
            })
        };
        let on_stop = Arc::clone(&stop);
        instrukt_core::process::on_stop(Box::new(move || on_stop()))?;
        let (wake, wakes) = mpsc::sync_channel::<()>(1);
        let started = clock();
        let recorder = Arc::new(Recorder {
            home: home.clone(),
            adapter,
            current,
            wiring,
            clock,
            started,
            adhoc: Mutex::default(),
            catch_up_lock: Mutex::new(()),
        });
        let worker_recorder = Arc::clone(&recorder);
        let handle = std::thread::Builder::new()
            .name(NAME.into())
            .spawn(move || {
                loop {
                    let ended = watch.watch(&worker_recorder.home, &mut |report| match report {
                        CapacityReport::Watching { gap } => {
                            crate::state::worker_state(&worker_recorder.home, NAME, None);
                            tracing::debug!(event = "quota_watch_reporting", gap);
                            if gap {
                                worker_recorder.catch_up_quota();
                                worker_recorder.catch_up_adhoc_turns();
                            }
                        }
                        CapacityReport::Exhausted(session, outcome) => {
                            worker_recorder.exhausted(session, outcome);
                        }
                        CapacityReport::TurnEnded(ended) => {
                            worker_recorder.turn_ended(ended);
                        }
                    });
                    if stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Err(error) = ended {
                        tracing::warn!(event = "quota_watch_broke_off", %error);
                        crate::state::worker_state(
                            &worker_recorder.home,
                            NAME,
                            Some(&error.to_string()),
                        );
                    }
                    if wakes.recv().is_err() {
                        break;
                    }
                }
            })?;
        Ok(Some(Self {
            recorder,
            wake: Some(wake),
            stop,
            handle: Some(handle),
        }))
    }

    /// Has a report that broke off start again.
    pub(super) fn wake(&self) {
        if let Some(wake) = &self.wake
            && let Err(TrySendError::Disconnected(())) = wake.try_send(())
        {
            tracing::warn!(event = "quota_watch_gone");
        }
    }

    /// Leaves a catch-up of ad hoc turn endings owed to the next
    /// reconciliation, which may still be waiting for a running one to end.
    pub(super) fn owe_adhoc_sweep(&self) {
        lock(&self.recorder.adhoc).sweep_owed = true;
    }

    /// The work that retries retained unconfirmed ad hoc turn endings and runs
    /// catch-up when a safety sweep or gap recovery is owed. It reads the
    /// runtime, writes state and may ask the project's home computer, so the
    /// run loop hands it to a thread.
    pub(super) fn adhoc_reconciliation(&self) -> impl FnOnce() + Send + 'static {
        let recorder = Arc::clone(&self.recorder);
        move || recorder.reconcile_adhoc_turns()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        (self.stop)();
        drop(self.wake.take());
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            tracing::error!(event = "quota_watch_panicked");
        }
    }
}
