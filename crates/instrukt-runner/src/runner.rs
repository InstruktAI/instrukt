//! Runner invocations (`work-dispatch`, "Execution contract"; `runner`
//! domain, "Runner invocation"): `instrukt tick` performs one wake-up's
//! work and `instrukt run` repeats it until stopped. One runner lock per
//! machine serializes them; a tick exits at once while it is held.
//!
//! A wake-up records itself, then considers every published project whose
//! effective configuration enables `events` or `todos`: with `events` on it
//! reads the event sources and delivers pending events to standing agents;
//! with `todos` on it dispatches eligible todos.

use std::sync::Arc;
use std::time::Duration;

use instrukt_core::config::{
    AdmissionError, Admitted, ConfigError, Configuration, Current, Env, Offer,
};
use instrukt_core::fsx::FsError;
use instrukt_core::github;
use instrukt_core::home::Home;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::consumers::{self, ConsumerError, ConsumerRuntime};
use crate::dispatch::{self, DispatchContext};
use crate::event_log::DbEventLog;
use crate::events::Event;
use crate::interfaces::{ProjectRef, RunnerWiring};
use crate::sources;
use crate::standing;
use crate::state::{RunnerState, StateError};
use crate::ticks;
use crate::transport::{EventScope, EventTransport, TransportError};

/// How long `instrukt run` waits for a tick in progress to finish.
const RUN_LOCK_WAIT: Duration = Duration::from_secs(120);

/// Fixed batch window after the first urgent GitHub change notice before an
/// early round begins, coalescing bursts without resetting on later notices.
const NOTICE_COALESCE_WINDOW: jiff::SignedDuration = jiff::SignedDuration::from_secs(5);

/// Minimum spacing between consecutive early notice-driven rounds.
const NOTICE_MIN_EARLY_GAP: jiff::SignedDuration = jiff::SignedDuration::from_secs(15);

/// Pause before retrying an early notice-driven round when the dispatch lock
/// is held by another invocation.
const NOTICE_LOCK_RETRY: Duration = Duration::from_millis(500);

/// Polling cadence when waiting on a file-backed test clock (`INSTRUKT_NOW=@...`).
const FILE_CLOCK_POLL: Duration = Duration::from_millis(50);

mod _awaited;
pub(crate) use _awaited::CANDIDATE_BOUND;
mod _command;
pub use _command::{Command, Invocation, LaunchOutcome, Maintenance, WorkerIdentity};
mod _dependency_updates;
mod _github_pass;
pub(crate) use _github_pass::RoundTrigger;
mod _capacity_watch;
mod _holder;
mod _pressure_watch;
mod _readiness;
mod _webhook_recovery;
pub(crate) use _webhook_recovery::{
    ConnectionStanding, DeliveryRecoveryState, connection_standing as webhook_connection_standing,
};

/// Live connection diagnostic published per hosted connector inside
/// `state/runner-hosts.json` (replacing the retired `connector_states` SQLite
/// table).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HostedConnector {
    pub company: String,
    pub connector: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// What a running `instrukt run` publishes about the connectors it hosts.
#[derive(serde::Serialize, serde::Deserialize)]
struct Hosting {
    pid: u32,
    started: String,
    /// Each hosted connector, with its live connection state and failure.
    connectors: Vec<HostedConnector>,
}

/// Publishes the connectors this `instrukt run` hosts (with live connection
/// state and failure) and this process's incarnation for `instrukt events status`.
pub fn publish_hosted(home: &Home, connectors: &[HostedConnector]) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let record = Hosting {
        pid: std::process::id(),
        started: _holder::own_incarnation()?,
        connectors: connectors.to_vec(),
    };
    let bytes = serde_json::to_vec(&record).map_err(std::io::Error::other)?;
    instrukt_core::fsx::atomic_write_with_permissions(
        &home.runner_hosts_file(),
        &bytes,
        std::fs::Permissions::from_mode(0o600),
    )
    .map_err(std::io::Error::other)
}

/// The connectors the running `instrukt run` hosts now: what it published,
/// believed only while that same process incarnation holds the runner lock
/// as a run, the service's or one started by hand. Nothing is hosted
/// otherwise.
pub fn hosted(home: &Home) -> Vec<HostedConnector> {
    let Some((holder, pid, started)) = _holder::live_holder(&home.runner_lock_file()) else {
        return Vec::new();
    };
    if !matches!(holder, _holder::Holder::Service | _holder::Holder::Run) {
        return Vec::new();
    }
    std::fs::read(home.runner_hosts_file())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Hosting>(&bytes).ok())
        .filter(|record| record.pid == pid && record.started == started)
        .map(|record| record.connectors)
        .unwrap_or_default()
}

/// Whether a live `instrukt run` or `instrukt run --service` process currently
/// holds `state/runner.lock`. A simultaneous `instrukt tick` is not a takeover.
pub(crate) fn live_run_or_service_active(home: &Home) -> bool {
    matches!(
        _holder::holder(&home.runner_lock_file()),
        Some(_holder::Holder::Service | _holder::Holder::Run)
    )
}

/// The argument the owned runner service passes to `instrukt run`.
pub const SERVICE_FLAG: &str = "--service";

/// A runner invocation could not run.
#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error("{0}")]
    NoDemand(&'static str),
    #[error("async runtime unavailable: {0}")]
    AsyncRuntime(std::io::Error),
    #[error(transparent)]
    History(#[from] crate::history::HistoryError),
    #[error(transparent)]
    Runtime(#[from] crate::runtime::RuntimeError),
    #[error("conversations: {0}")]
    Conversations(String),
    #[error(
        "instrukt's runner service is already running `instrukt run`, which serves every enabled module; no second run is started"
    )]
    ServiceRunning,
    #[error(
        "the runner service timed out waiting {waited:?} for the runner lock; holder: {holder}"
    )]
    ServiceLockTimeout {
        waited: Duration,
        holder: &'static str,
    },
    #[error(
        "cannot publish the runner lock's holder in {}: {source}; restore write access to the state directory",
        path.display()
    )]
    HolderUnpublished {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("the event worker panicked; retained entries remain recoverable")]
    EventWorkerPanicked,
    #[error(transparent)]
    Admission(#[from] AdmissionError),
    #[error(transparent)]
    Consumer(#[from] ConsumerError),
    #[error(transparent)]
    Pattern(#[from] crate::events::TypePatternError),
    #[error(transparent)]
    Machine(#[from] instrukt_core::machine::MachineError),
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Lock(#[from] FsError),
    #[error(transparent)]
    State(#[from] StateError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Publication(#[from] instrukt_core::publication::PublicationStateError),
}

/// What an invocation works with.
pub struct RunnerContext<'a> {
    pub home: &'a Home,
    pub env: &'a Env,
    pub tz: &'a TimeZone,
    pub wiring: &'a RunnerWiring,
    /// What this running process already raised of knowledge proposals.
    pub reports: &'a crate::review::ProposalReports,
    /// Host-made outside-call meter shared across the invocation.
    pub meter: &'a instrukt_outside::CallMeter,
}

/// A project the runner considers, with its effective configuration.
pub struct Considered {
    pub project: ProjectRef,
    pub config: Configuration,
    pub todos: bool,
    pub events: bool,
    /// Admitted for automatic review here, as far as nothing but GitHub
    /// decides; readiness is asked once per pass.
    pub review: bool,
    /// Admitted for contributor pull-request intake here (`review` and `todos`
    /// admitted, `review.contributor_intake: true`, and no prerequisite finding).
    pub contributor_intake: bool,
    /// Worktree reclamation of the declared regenerable output admitted.
    pub reclamation: bool,
    /// The regenerable output the project declares, as admitted.
    pub regenerable: Vec<instrukt_core::config::RegenerablePath>,
}

/// The published projects that switch on `todos` or `events`. A project
/// whose checkout is gone or whose layer could not be loaded is not among
/// them. A finding withholds only its module's own work: the project is
/// still considered, with that module off.
pub fn considered(admitted: &Admitted) -> Vec<Considered> {
    admitted
        .projects()
        .iter()
        .filter(|project| project.switched)
        .map(|project| {
            let regenerable = project
                .reclamation
                .then(|| project.config.regenerable().ok())
                .flatten();
            Considered {
                project: ProjectRef {
                    slug: project.slug.clone(),
                    root: project.checkout.clone(),
                },
                config: project.config.clone(),
                todos: project.todos,
                events: project.events,
                review: project.review,
                contributor_intake: project.contributor_intake,
                reclamation: regenerable.is_some(),
                regenerable: regenerable.unwrap_or_default(),
            }
        })
        .collect()
}

/// Whether a tick did its work or found the runner busy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickOutcome {
    Done,
    /// Another invocation holds the runner lock.
    Busy,
}

/// Result of [`tick_phase`]: preserves [`TickOutcome`] while reporting any
/// nightly work selected during the locked wake to run after locks release.
pub(super) struct TickPhase {
    pub(super) outcome: TickOutcome,
    pub(super) feedback_due: bool,
}

/// One wake-up at the moment it is invoked; exits at once when the runner
/// lock is held. Its configuration is admitted at its start: an invalid
/// machine layer or `agents.yaml` refuses it, and what was not admitted is
/// left out. `clock` is read again only where an answer's own time matters.
pub fn tick(
    cx: &RunnerContext<'_>,
    clock: &(dyn Fn() -> Timestamp + Sync),
) -> Result<TickOutcome, RunnerError> {
    tick_phase(cx, clock, None).map(|phase| phase.outcome)
}

/// [`tick`] with the CLI's detached self-update launcher, reporting the
/// nightly work selected during the locked wake.
pub(super) fn tick_phase(
    cx: &RunnerContext<'_>,
    clock: &(dyn Fn() -> Timestamp + Sync),
    launcher: Option<&dyn Fn(Duration) -> LaunchOutcome>,
) -> Result<TickPhase, RunnerError> {
    // The scheduler's moment is the tick's arrival: the locking, admission
    // and readiness work below never make an on-time occurrence late.
    let tick_started = std::time::Instant::now();
    let now = clock();
    let state = RunnerState::new(cx.home);
    let Some(runner) = _holder::tick(cx.home)? else {
        return Ok(TickPhase {
            outcome: TickOutcome::Busy,
            feedback_due: false,
        });
    };
    let candidate = Admitted::load(cx.home)?;
    Admission::default().report(&candidate.findings);
    // The wake uses what it admitted: nothing in this process reads the
    // configuration files on its own.
    let current = Current::new(candidate.generation);
    instrukt_core::config::serve(cx.home, &current);
    let admitted = current.get();
    // The computer fleet's step runs before the dispatch gate is tried, so a
    // tick that finds it taken still keeps its membership entry and answers
    // waiting evaluation requests within their life.
    crate::computer_fleet::tick_step(cx.home, admitted.global(), cx.wiring, clock());
    // Evaluate local home backup staleness and nearing outside-service allowances
    // under the runner lock independently of event-platform or wake failures.
    crate::backup::check_staleness_on_wake(
        cx.home,
        admitted.global(),
        cx.env,
        cx.wiring.company.as_deref(),
        now,
    );
    if let Some(company) = cx.wiring.company.as_deref() {
        crate::mcp::complete_pending_company_sign_ins(cx.home, cx.env, company, cx.meter, now);
    }
    crate::outside_calls::notify_nearing_allowances(
        cx.home,
        admitted.global(),
        cx.env,
        cx.wiring.company.as_deref(),
        now,
    );
    let considered = with_their_keeper(cx.home, considered(&admitted));
    let host_admission =
        crate::host_resources::evaluate_wake(crate::host_resources::WakeAdmissionContext {
            home: cx.home,
            state: &state,
            env: cx.env,
            admitted: &admitted,
            considered: &considered,
            wiring: cx.wiring,
            now,
            deferred_reclamation_busy: false,
            pressure_watch_active: false,
        });
    let Some(invocation) = crate::keyed::RuntimeInvocation::try_acquire(cx.home)?
        .map(|inv| inv.with_attribution(cx.wiring.session_attribution.clone()))
    else {
        tracing::info!(event = "tick_runner_busy");
        return Ok(TickPhase {
            outcome: TickOutcome::Busy,
            feedback_due: false,
        });
    };
    // Readiness is refreshed once, on entry, before any start; a failure
    // leaves the starts with the configured order. The token is revoked when
    // the tick ends.
    let mut readiness = admitted
        .global()
        .runner_runtime()
        .ok()
        .and_then(|runtime| cx.wiring.runtimes.adapter(runtime.name(), cx.env).ok())
        .and_then(|adapter| adapter.readiness());
    if let Some(readiness) = readiness.as_mut() {
        _readiness::refresh(cx.home, readiness.as_mut(), clock, &mut true);
    }
    let outside_gate = instrukt_outside::Gate::new(
        Arc::new(move || now),
        Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    );
    let owed = OwedSources::default();
    let woke = event_platform(cx, &state, &admitted, false).and_then(|platform| {
        wake(
            cx,
            &state,
            now,
            clock,
            &admitted,
            &considered,
            &outside_gate,
            platform.as_ref(),
            WakeMode {
                drain: true,
                service_start: false,
                owed: &owed,
                host_admission,
            },
            &invocation,
        )
    });
    // The tick's readiness ends with it: its token is revoked and its failure
    // file, if a failed refresh left one, removed.
    if readiness.take().is_some() {
        _readiness::ended(cx.home);
    }
    drop(invocation);
    let mut staged = crate::reclamation::Reported::default();
    let mut observations = crate::reclamation::PassObservations::default();
    let standings =
        crate::reclamation::read_standings(&considered, cx.wiring, &mut staged, &mut observations);
    crate::reclamation::stage_idle(
        &considered,
        &standings,
        cx.wiring,
        &mut staged,
        &mut observations,
    );
    let deferred = crate::reclamation::Deferred::prepare(
        cx.home,
        cx.env,
        &admitted,
        &considered,
        standings,
        cx.wiring,
        observations,
    );
    // Deleting staged output and releasing delivered worktrees runs once the
    // runner lock is released, so the next invocation and every command are
    // not held up by it; this tick itself returns only once it is done.
    drop(runner);
    if let Some(deferred) = deferred {
        deferred.run(&mut crate::reclamation::Reported::default(), now);
    }
    crate::self_update::tick_route_pass(
        &crate::self_update::PassContext {
            home: cx.home,
            config: admitted.global(),
            env: cx.env,
            company: cx.wiring.company.as_deref(),
            meter: Some(cx.meter),
            now: clock(),
        },
        &admitted,
        tick_started,
        launcher,
    );
    let finish_now = clock();
    if !cx.meter.is_empty() {
        crate::outside_calls::record_handover(cx.home, cx.meter.drain(), finish_now);
        crate::outside_calls::notify_nearing_allowances(
            cx.home,
            admitted.global(),
            cx.env,
            cx.wiring.company.as_deref(),
            finish_now,
        );
    }
    // The CLI arranges finite retention work in a private process; a tick
    // cannot leave a thread behind when its caller process exits.
    let wake_outcome = woke?;
    if wake_outcome.sweep {
        let now = clock();
        crate::keyed::maintain_obsolete_feedback_starts(
            cx.home,
            cx.env,
            &cx.wiring.runtimes,
            now,
            crate::keyed::FeedbackRetirementSeek::TimeHashed(now),
        );
    }
    Ok(TickPhase {
        outcome: TickOutcome::Done,
        feedback_due: wake_outcome.feedback_due,
    })
}

/// What the run loop last reported of its admission, so a finding is
/// logged when it appears or changes, not on every wake.
#[derive(Default)]
struct Admission {
    reported: Vec<String>,
}

impl Admission {
    fn report(&mut self, findings: &[instrukt_core::config::Finding]) {
        let now: Vec<String> = findings.iter().map(ToString::to_string).collect();
        if now == self.reported {
            return;
        }
        for finding in &now {
            if !self.reported.contains(finding) {
                tracing::warn!(event = "configuration_not_admitted", finding = %finding);
            }
        }
        self.reported = now;
    }
}

/// The long-lived runner: a wake-up each `interval` until the process is
/// stopped, holding the runner lock throughout. Its configuration is one
/// admitted generation, built when it starts and again on every wake; what
/// depends on something outside instrukt retries in its own thread.
fn run(
    cx: &RunnerContext<'_>,
    clock: impl Fn() -> Timestamp + Send + Sync + 'static,
    interval: Duration,
    service: bool,
) -> Result<(), RunnerError> {
    let state = RunnerState::new(cx.home);
    let _runner = _holder::run(cx.home, service)?;
    // Initialize the shared schema before independent workers open connections.
    drop(instrukt_core::state_db::StateDb::open(cx.home).map_err(StateError::from)?);
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(clock);
    // The gate: nothing starts on an invalid machine layer or agents.yaml.
    let mut admission = Admission::default();
    let candidate = Admitted::load(cx.home)?;
    admission.report(&candidate.findings);
    let current = Current::new(candidate.generation);
    // From here on every part of this runner uses the generation in force:
    // nothing in its process reads the configuration files on its own.
    instrukt_core::config::serve(cx.home, &current);
    crate::self_update::complete_pending_convergence(&crate::self_update::PassContext {
        home: cx.home,
        config: current.get().global(),
        env: cx.env,
        company: cx.wiring.company.as_deref(),
        meter: Some(cx.meter),
        now: clock(),
    });
    crate::state::admission_outcome(cx.home, clock(), crate::state::AdmissionOutcome::Replaced);
    // Readiness is kept on a thread of its own: refreshed now and on each
    // wake, never by a start.
    let adapter = current
        .get()
        .global()
        .runner_runtime()
        .ok()
        .and_then(|runtime| cx.wiring.runtimes.adapter(runtime.name(), cx.env).ok());
    let readiness = match adapter.as_ref().and_then(|adapter| adapter.readiness()) {
        Some(readiness) => {
            match _readiness::Worker::start(cx.home, readiness, Arc::clone(&clock)) {
                Ok(worker) => Some(worker),
                Err(error) => {
                    tracing::error!(event = "readiness_worker_unstarted", %error);
                    None
                }
            }
        }
        None => None,
    };
    let pressure_watch = adapter.as_ref().and_then(|adapter| {
        _pressure_watch::Worker::start(cx.home, Arc::clone(adapter), Arc::clone(&clock))
            .unwrap_or_else(|error| {
                tracing::error!(event = "pressure_watch_unstarted", %error);
                None
            })
    });
    let quota_watch = adapter.and_then(|adapter| {
        _capacity_watch::Worker::start(
            cx.home,
            adapter,
            current.clone(),
            cx.wiring.clone(),
            Arc::clone(&clock),
        )
        .unwrap_or_else(|error| {
            tracing::error!(event = "quota_watch_unstarted", %error);
            None
        })
    });
    let mut platform: Option<EventPlatform> = None;
    // The transport settings the event platform was prepared on.
    let mut platform_transport: Option<serde_yaml_ng::Value> = None;
    let mut readers: Option<consumers::ConsumerWorkers> = None;
    let mut handover_pending = false;
    let mut history = crate::history::Readers::default();
    let mut evaluation = crate::computer_fleet::EvaluationHost::default();
    let mut peer_commands = crate::computer_fleet::CommandHost::default();
    let (supervise, mut supervision) = tokio::sync::mpsc::channel::<()>(8);
    let company = cx.wiring.company.as_ref();
    let initial = current.get();
    crate::jailed::reap_on_startup(cx.home, &initial, clock());
    if let Some(company) = company {
        let now = clock();
        if let Err(error) = company.maintain_conversations(cx.home, &initial, now) {
            tracing::warn!(event = "conversation_maintenance_failed", %error);
        }
        crate::mcp::complete_pending_company_sign_ins(
            cx.home,
            cx.env,
            company.as_ref(),
            cx.meter,
            now,
        );
    }
    let publisher: Arc<dyn crate::interfaces::ConversationPublisher> =
        Arc::new(consumers::LiveConversationPublisher::new(current.clone()));
    let mut conv_consumer = consumers::ConversationConsumerHost::new(supervise.clone());
    let mut connections = match company {
        Some(company) => Some(
            company
                .start(crate::interfaces::CompanyStart {
                    home: cx.home,
                    current: &current,
                    env: cx.env,
                    clock: Arc::clone(&clock),
                    publisher,
                    supervise,
                })
                .map_err(|e| RunnerError::Conversations(e.0))?,
        ),
        None => None,
    };
    if company.is_some() {
        conv_consumer.reconcile(cx, &state, &current, &initial, &clock);
        conv_consumer.check_connectors(&initial, connections.as_mut());
    }
    let rt = instrukt_outside::runtime::runtime().map_err(RunnerError::AsyncRuntime)?;
    // Worktree reclamation: what the wakes reported, and the thread its
    // deferred work runs on, started again for each wake once it ended.
    let mut reclaimed = crate::reclamation::Reported::default();
    let mut deferred = DeferredPass::Idle(crate::reclamation::Reported::default());
    // Thread retention: the thread its passes run on, carrying what they
    // reported across wakes.
    let mut retention = DeferredPass::Idle(crate::thread_retention::Reported::default());
    // Runtime-activity capture: bounded background pass off the command path.
    let mut activity_capture = DeferredPass::Idle(());
    // Sweep- and nightly-tied background work shared between minute rounds and
    // early notice-driven rounds so whichever round consumes a cadence starts it.
    let mut scheduled_work = ScheduledWakeWork::new();
    let feedback_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    struct StopOnDrop(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let _stop_feedback_on_drop = StopOnDrop(Arc::clone(&feedback_stop));
    // Self-update: periodic GitHub Releases polling and verified binary updates.
    let self_update_gate = crate::self_update::make_gate(Arc::clone(&clock));
    let outside_gate = instrukt_outside::Gate::new(
        Arc::clone(&clock),
        Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    );
    let (self_update_restart_tx, mut self_update_restart_rx) = tokio::sync::mpsc::channel::<()>(1);
    let mut self_update = DeferredPass::Idle(false);
    tracing::info!(event = "runner_started");
    // A skipped wake stays in status until the next wake that is not skipped;
    // one left by an earlier runner is cleared by this runner's first.
    let mut skipped = true;
    // The first wake after runner service startup runs a safety sweep regardless
    // of when an earlier process swept, then hands off to `runner.sweep` cadence.
    let mut service_start = true;
    // Transient in-process owed GitHub reads retained across wakes in `run`.
    let owed = OwedSources::default();
    // Clock timestamp of the most recent early notice-driven round.
    let mut last_early_round: Option<Timestamp> = None;
    loop {
        // The interval on the operator's clock runs from when this wake
        // began, however long its work takes.
        let woke_at = clock();
        // Every wake admits the files again; an invalid change leaves the
        // current generation in force and is reported.
        match Admitted::load(cx.home) {
            Ok(candidate) => {
                admission.report(&candidate.findings);
                let offered = current.offer(candidate);
                if offered == Offer::Kept {
                    tracing::debug!(event = "configuration_kept");
                }
                let outcome = match offered {
                    Offer::Replaced => crate::state::AdmissionOutcome::Replaced,
                    Offer::Kept => crate::state::AdmissionOutcome::Kept,
                };
                crate::state::admission_outcome(cx.home, clock(), outcome);
            }
            Err(error) => {
                admission.report(&[]);
                tracing::warn!(event = "configuration_kept", error = %error);
                crate::state::admission_outcome(
                    cx.home,
                    clock(),
                    crate::state::AdmissionOutcome::Kept,
                );
            }
        }
        let admitted = current.get();
        // Evaluate local home backup staleness and nearing outside-service allowances
        // under the runner lock on every wake independently of RuntimeInvocation::acquire.
        crate::backup::check_staleness_on_wake(
            cx.home,
            admitted.global(),
            cx.env,
            cx.wiring.company.as_deref(),
            woke_at,
        );
        crate::outside_calls::notify_nearing_allowances(
            cx.home,
            admitted.global(),
            cx.env,
            cx.wiring.company.as_deref(),
            woke_at,
        );
        if let Some(readiness) = &readiness {
            readiness.wake();
        }
        if let Some(watch) = &pressure_watch {
            watch.wake();
        }
        if let Some(watch) = &quota_watch {
            watch.wake();
        }
        // An event platform holds the transport it was prepared on: a
        // generation admitting other transport settings prepares it again.
        let transport_settings = admitted
            .global()
            .get(Some(instrukt_core::config::NATS_KEY), cx.env)
            .ok();
        if let Some(company) = company {
            if let Err(error) = company.maintain_conversations(cx.home, &admitted, woke_at) {
                tracing::warn!(event = "conversation_maintenance_failed", %error);
            }
            crate::mcp::complete_pending_company_sign_ins(
                cx.home,
                cx.env,
                company.as_ref(),
                cx.meter,
                woke_at,
            );
            conv_consumer.reconcile(cx, &state, &current, &admitted, &clock);
            conv_consumer.check_connectors(&admitted, connections.as_mut());
        }
        if platform.is_some() && (handover_pending || platform_transport != transport_settings) {
            handover_pending = true;
            if readers
                .as_ref()
                .is_none_or(consumers::ConsumerWorkers::stop_for_handover)
            {
                tracing::info!(
                    event = "event_platform_replaced",
                    cause = "transport settings changed"
                );
                readers = None;
                if let Some(old) = platform.take() {
                    owed.retain_mailbox(&old.notices);
                }
                handover_pending = false;
                crate::state::worker_state(cx.home, consumers::RUNNER_TRANSITION, None);
            } else {
                tracing::warn!(
                    event = "consumer_source_transition_deferred",
                    "previous readers are still stopping"
                );
                crate::state::worker_state(
                    cx.home,
                    consumers::RUNNER_TRANSITION,
                    Some("waiting for previous readers to stop"),
                );
            }
        }
        history.refresh(cx.home, cx.env, &current, cx.wiring, Arc::clone(&clock));
        evaluation.refresh(cx.home, cx.env, &current, cx.wiring, &clock);
        peer_commands.refresh(cx.home, cx.env, &current, cx.wiring);
        let considered = with_their_keeper(cx.home, considered(&admitted));
        let (deferred_reclamation_busy, next_deferred) =
            match deferred.settled("worktree_reclamation_thread_ended") {
                Ok(reported) => (false, DeferredPass::Idle(reported)),
                Err(running) => (true, running),
            };
        deferred = next_deferred;
        let host_admission =
            crate::host_resources::evaluate_wake(crate::host_resources::WakeAdmissionContext {
                home: cx.home,
                state: &state,
                env: cx.env,
                admitted: &admitted,
                considered: &considered,
                wiring: cx.wiring,
                now: woke_at,
                deferred_reclamation_busy,
                pressure_watch_active: pressure_watch.is_some(),
            });
        let events_enabled = admitted.events_admitted();
        if platform.is_none() && events_enabled {
            match event_platform(cx, &state, &admitted, true) {
                Ok(Some(prepared)) => match prepared.start(&clock) {
                    Ok(started) => {
                        crate::state::worker_state(cx.home, consumers::RUNNER_TRANSITION, None);
                        readers = Some(started);
                        platform = Some(prepared);
                        platform_transport = transport_settings.clone();
                        handover_pending = false;
                    }
                    Err(error) => tracing::error!(event = "event_readers_unstarted", %error),
                },
                Ok(None) => {}
                Err(error) => tracing::error!(event = "event_platform_unprepared", %error),
            }
        }
        let platform_enabled =
            events_enabled && !handover_pending && platform_transport == transport_settings;
        // A dispatch lock held past its wait skips this wake; the relay,
        // connections, readers and history go on in their own threads.
        match crate::keyed::RuntimeInvocation::acquire(cx.home, RUN_LOCK_WAIT)
            .map(|inv| inv.with_attribution(cx.wiring.session_attribution.clone()))
        {
            Ok(invocation) => {
                if std::mem::take(&mut skipped) {
                    crate::state::skipped_wake(cx.home, None);
                }
                let outcome = match wake(
                    cx,
                    &state,
                    clock(),
                    &*clock,
                    &admitted,
                    &considered,
                    &outside_gate,
                    platform.as_ref().filter(|_| platform_enabled),
                    WakeMode {
                        drain: false,
                        service_start,
                        owed: &owed,
                        host_admission,
                    },
                    &invocation,
                ) {
                    Ok(outcome) => {
                        service_start = false;
                        outcome
                    }
                    Err(err) => {
                        tracing::error!(event = "runner_wakeup_failed", error = %err);
                        WakeOutcome::default()
                    }
                };
                drop(invocation);
                deferred = reclaim(
                    cx,
                    &admitted,
                    &considered,
                    &mut reclaimed,
                    deferred,
                    woke_at,
                );
                activity_capture =
                    capture_activity(cx.home, cx.env, &admitted, cx.wiring, activity_capture);
                retention = retain(cx.home, cx.env, &admitted, cx.wiring, &clock, retention);
                scheduled_work.apply(
                    cx,
                    &admitted,
                    &clock,
                    &feedback_stop,
                    quota_watch.as_ref(),
                    outcome,
                );
            }
            Err(error) => {
                tracing::warn!(event = "runner_wakeup_skipped", %error);
                crate::state::skipped_wake(cx.home, Some((clock(), &error.to_string())));
                skipped = true;
            }
        }
        self_update = match self_update.settled("self_update_pass_panicked") {
            Ok(true) => return Ok(()),
            Ok(false) => {
                let home = cx.home.clone();
                let admitted_pass = Arc::clone(&admitted);
                let env = cx.env.clone();
                let company = cx.wiring.company.clone();
                let gate = Arc::clone(&self_update_gate);
                let meter = cx.meter.clone();
                let clock_pass = Arc::clone(&clock);
                let restart_tx = self_update_restart_tx.clone();
                DeferredPass::start(
                    "self-update",
                    "self_update_pass_unstarted",
                    false,
                    move |restart| {
                        let pass_cx = crate::self_update::PassContext {
                            home: &home,
                            config: admitted_pass.global(),
                            env: &env,
                            company: company.as_deref(),
                            meter: Some(&meter),
                            now: woke_at,
                        };
                        if crate::self_update::execute_deferred_pass(
                            &pass_cx,
                            &admitted_pass,
                            Some(gate.as_ref()),
                            service,
                            &*clock_pass,
                        ) {
                            *restart = true;
                            let _ = restart_tx.try_send(());
                        }
                    },
                )
            }
            Err(running) => running,
        };
        if !cx.meter.is_empty() {
            let flush_now = clock();
            crate::outside_calls::record_handover(cx.home, cx.meter.drain(), flush_now);
            crate::outside_calls::notify_nearing_allowances(
                cx.home,
                admitted.global(),
                cx.env,
                cx.wiring.company.as_deref(),
                flush_now,
            );
        }
        // Wait for the interval (in real time, or on a file-overridden clock),
        // an activation wake-up, an early notice-driven round, or a supervised
        // worker's end.
        enum WaitEvent {
            Wake,
            Deliver,
            NoticeWake,
            Supervise,
            ClockCheck,
            SelfUpdateRestart,
        }
        let deadline = tokio::time::Instant::now() + interval;
        let interval_on_clock =
            jiff::SignedDuration::try_from(interval).unwrap_or(jiff::SignedDuration::MAX);
        let file_clock = cx
            .env
            .get("INSTRUKT_NOW")
            .is_some_and(|value| value.starts_with('@'));
        let mut wakeups_open = platform.is_some();
        let mut early_retry_at: Option<std::time::Instant> = None;
        loop {
            let now = clock();
            if now.duration_since(woke_at) >= interval_on_clock
                || tokio::time::Instant::now() >= deadline
            {
                break;
            }
            let early_due = platform
                .as_ref()
                .filter(|_| platform_enabled)
                .and_then(|platform| {
                    early_round_due(platform.notices.urgent_since(), last_early_round, now)
                })
                .filter(|due| due.duration_since(woke_at) < interval_on_clock);
            let early_deadline = early_due.and_then(|due| {
                if let Some(retry) = early_retry_at {
                    return Some(tokio::time::Instant::from_std(retry))
                        .filter(|target| *target < deadline);
                }
                if due <= now {
                    return Some(tokio::time::Instant::now());
                }
                if file_clock {
                    // Under a file-backed clock, wait until the clock itself
                    // reaches `due` instead of sleeping on wall-clock time.
                    return None;
                }
                let remaining = Duration::try_from(due.duration_since(now))
                    .unwrap_or(Duration::ZERO)
                    .min(Duration::from_secs(
                        NOTICE_MIN_EARLY_GAP.as_secs().unsigned_abs(),
                    ));
                Some(tokio::time::Instant::now() + remaining).filter(|target| *target < deadline)
            });
            let event = rt.block_on(async {
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => WaitEvent::Wake,
                    () = async {
                        match early_deadline {
                            Some(target) => tokio::time::sleep_until(target).await,
                            None => std::future::pending().await,
                        }
                    }, if early_deadline.is_some() => WaitEvent::NoticeWake,
                    Some(()) = supervision.recv() => WaitEvent::Supervise,
                    Some(()) = self_update_restart_rx.recv() => WaitEvent::SelfUpdateRestart,
                    woken = async {
                        match platform.as_mut() {
                            Some(platform) => platform.wakeups.recv().await,
                            None => std::future::pending().await,
                        }
                    }, if wakeups_open => match woken {
                        Some(()) => WaitEvent::Deliver,
                        None => {
                            wakeups_open = false;
                            WaitEvent::ClockCheck
                        }
                    },
                    () = tokio::time::sleep(FILE_CLOCK_POLL), if file_clock => {
                        WaitEvent::ClockCheck
                    }
                }
            });
            match event {
                WaitEvent::Wake => break,
                // An accepted activation is handed over at once; an urgent
                // GitHub change notice schedules a coalesced early round via
                // `early_deadline` above.
                // A held dispatch lock leaves it to the round: the loop never
                // waits on it here.
                WaitEvent::Deliver => match crate::keyed::RuntimeInvocation::try_acquire(cx.home)
                    .map(|opt| {
                        opt.map(|inv| inv.with_attribution(cx.wiring.session_attribution.clone()))
                    }) {
                    Ok(Some(invocation)) => {
                        if let Err(error) = deliver(cx, &state, clock(), &invocation) {
                            tracing::error!(event = "runner_delivery_failed", %error);
                        }
                    }
                    Ok(None) => tracing::debug!(event = "runner_delivery_deferred"),
                    Err(error) => tracing::warn!(event = "runner_delivery_skipped", %error),
                },
                WaitEvent::NoticeWake => {
                    match crate::keyed::RuntimeInvocation::try_acquire(cx.home).map(|opt| {
                        opt.map(|inv| inv.with_attribution(cx.wiring.session_attribution.clone()))
                    }) {
                        Ok(Some(invocation)) => {
                            early_retry_at = None;
                            last_early_round = Some(clock());
                            if let Err(err) = execute_early_round(
                                EarlyRoundContext {
                                    cx,
                                    state: &state,
                                    clock: &clock,
                                    admitted: &admitted,
                                    considered: &considered,
                                    outside_gate: &outside_gate,
                                    platform: platform.as_ref().filter(|_| platform_enabled),
                                    owed: &owed,
                                    host_admission,
                                    feedback_stop: &feedback_stop,
                                    quota_watch: quota_watch.as_ref(),
                                },
                                invocation,
                                &mut service_start,
                                &mut scheduled_work,
                            ) {
                                tracing::error!(event = "runner_early_wakeup_failed", error = %err);
                            }
                        }
                        Ok(None) => {
                            tracing::debug!(event = "runner_early_wakeup_deferred");
                            early_retry_at = Some(std::time::Instant::now() + NOTICE_LOCK_RETRY);
                        }
                        Err(error) => {
                            tracing::warn!(event = "runner_early_wakeup_skipped", %error);
                            early_retry_at = Some(std::time::Instant::now() + NOTICE_LOCK_RETRY);
                        }
                    }
                }
                WaitEvent::Supervise => {
                    conv_consumer.check_connectors(&current.get(), connections.as_mut());
                }
                WaitEvent::ClockCheck => {}
                WaitEvent::SelfUpdateRestart => return Ok(()),
            }
        }
    }
}

/// A pass of the run loop's deferred work: idle with what its last pass
/// reported, or running on its thread, which hands that report back.
enum DeferredPass<R> {
    Idle(R),
    Running(std::thread::JoinHandle<R>),
}

impl<R: Default + Send + 'static> DeferredPass<R> {
    /// The last pass's report once none runs; a pass still running is handed
    /// back as it is. A thread that ended by a panic is logged as `ended` and
    /// its report is lost.
    fn settled(self, ended: &'static str) -> Result<R, Self> {
        match self {
            Self::Running(thread) if !thread.is_finished() => Err(Self::Running(thread)),
            Self::Running(thread) => Ok(thread.join().unwrap_or_else(|_| {
                tracing::error!(event = ended);
                R::default()
            })),
            Self::Idle(reported) => Ok(reported),
        }
    }

    /// `work` on a thread named `name`, carrying `reported`; a thread that
    /// cannot start is logged as `unstarted`, and the pass is idle with a
    /// fresh report.
    fn start(
        name: &str,
        unstarted: &'static str,
        reported: R,
        work: impl FnOnce(&mut R) + Send + 'static,
    ) -> Self {
        let mut carried = reported;
        match std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                work(&mut carried);
                carried
            }) {
            Ok(thread) => Self::Running(thread),
            Err(error) => {
                tracing::error!(event = unstarted, %error);
                Self::Idle(R::default())
            }
        }
    }
}

/// Worktree reclamation after a run-loop wake: the declared output of idle
/// worktrees is moved out now, reported in `staged`, and the deferred work
/// starts on a thread of its own once the one an earlier wake started has
/// ended. The two passes keep separate reports, so neither overwrites what
/// the other observed. A thread that ended by a panic is logged and its
/// report is lost; the next one starts.
fn reclaim(
    cx: &RunnerContext<'_>,
    admitted: &Admitted,
    considered: &[Considered],
    staged: &mut crate::reclamation::Reported,
    pass: DeferredPass<crate::reclamation::Reported>,
    now: Timestamp,
) -> DeferredPass<crate::reclamation::Reported> {
    let mut observations = crate::reclamation::PassObservations::default();
    let standings =
        crate::reclamation::read_standings(considered, cx.wiring, staged, &mut observations);
    crate::reclamation::stage_idle(considered, &standings, cx.wiring, staged, &mut observations);
    let reported = match pass.settled("worktree_reclamation_thread_ended") {
        Ok(reported) => reported,
        Err(running) => return running,
    };
    let Some(deferred) = crate::reclamation::Deferred::prepare(
        cx.home,
        cx.env,
        admitted,
        considered,
        standings,
        cx.wiring,
        observations,
    ) else {
        return DeferredPass::Idle(reported);
    };
    DeferredPass::start(
        "worktree-reclamation",
        "worktree_reclamation_unstarted",
        reported,
        move |carried| deferred.run(carried, now),
    )
}

/// Time budget for one background runtime-activity capture pass.
const ACTIVITY_CAPTURE_BUDGET: Duration = Duration::from_secs(60);

/// Session cap per background runtime-activity capture pass.
const ACTIVITY_CAPTURE_MAX_SESSIONS: usize = 256;

/// Collects every registered project checkout and hosted company home on this
/// computer as runtime-activity capture targets.
pub fn activity_capture_targets(admitted: &Admitted) -> Vec<crate::interfaces::CaptureTarget> {
    let mut targets = Vec::with_capacity(admitted.projects().len() + admitted.companies().len());
    for project in admitted.projects() {
        targets.push(crate::interfaces::CaptureTarget {
            checkout: project.checkout.clone(),
            scope: crate::interfaces::AttributionScope::Project(project.slug.clone()),
        });
    }
    for company in admitted.companies() {
        targets.push(crate::interfaces::CaptureTarget {
            checkout: company.dir.clone(),
            scope: crate::interfaces::AttributionScope::Company(company.name.clone()),
        });
    }
    targets
}

/// Runs one bounded background runtime-activity capture pass, logging via
/// `tracing` only (no persisted worker failure files under `state/runner-workers/`).
fn run_activity_capture(home: &Home, env: &Env, admitted: &Admitted, wiring: &RunnerWiring) {
    let targets = activity_capture_targets(admitted);
    if !targets.is_empty() {
        run_activity_capture_targets(home, env, wiring, &targets);
    }
}

fn run_activity_capture_targets(
    home: &Home,
    env: &Env,
    wiring: &RunnerWiring,
    targets: &[crate::interfaces::CaptureTarget],
) {
    let budget = crate::interfaces::CaptureBudget {
        max_sessions: ACTIVITY_CAPTURE_MAX_SESSIONS,
        deadline: std::time::Instant::now() + ACTIVITY_CAPTURE_BUDGET,
    };
    match wiring
        .behavioral_extraction
        .capture(home, env, &wiring.runtimes, targets, budget)
    {
        Ok(crate::interfaces::CaptureSummary::Completed { sessions, acts }) => {
            if sessions > 0 {
                tracing::info!(event = "runtime_activity_captured", sessions, acts);
            } else {
                tracing::debug!(event = "runtime_activity_up_to_date");
            }
        }
        Ok(crate::interfaces::CaptureSummary::Unsupported) => {
            tracing::debug!(event = "runtime_activity_capture_unsupported");
        }
        Err(error) => {
            tracing::warn!(event = "runtime_activity_capture_failed", %error);
        }
    }
}

/// Background runtime-activity capture after a run-loop wake: starts on its own
/// thread once the previous pass has settled.
fn capture_activity(
    home: &Home,
    env: &Env,
    admitted: &Admitted,
    wiring: &RunnerWiring,
    pass: DeferredPass<()>,
) -> DeferredPass<()> {
    if let Err(running) = pass.settled("activity_capture_thread_ended") {
        return running;
    }
    let targets = activity_capture_targets(admitted);
    if targets.is_empty() {
        return DeferredPass::Idle(());
    }
    let home = home.clone();
    let env = env.clone();
    let wiring = wiring.clone();
    DeferredPass::start(
        "activity-capture",
        "activity_capture_unstarted",
        (),
        move |()| run_activity_capture_targets(&home, &env, &wiring, &targets),
    )
}

/// Thread retention after a run-loop wake: a pass starts on a thread of its
/// own once the one an earlier wake started has ended, while the admitted
/// window is set. A thread that ended by a panic is logged and its report is
/// lost; the next one starts.
fn retain(
    home: &Home,
    env: &Env,
    admitted: &Arc<Admitted>,
    wiring: &RunnerWiring,
    clock: &Arc<dyn Fn() -> Timestamp + Send + Sync>,
    pass: DeferredPass<crate::thread_retention::Reported>,
) -> DeferredPass<crate::thread_retention::Reported> {
    let reported = match pass.settled("thread_retention_thread_ended") {
        Ok(reported) => reported,
        Err(running) => return running,
    };
    let retention = crate::thread_retention::Pass::prepare(home, env, admitted, wiring);
    let helpdesk_needed = home.helpdesk_db_file().exists()
        || admitted
            .companies()
            .iter()
            .any(|c| c.jailed_runtime.is_some());
    if retention.is_none() && !helpdesk_needed {
        return DeferredPass::Idle(reported);
    }
    let clock = Arc::clone(clock);
    let home = home.clone();
    let admitted = Arc::clone(admitted);
    DeferredPass::start(
        "thread-retention",
        "thread_retention_unstarted",
        reported,
        move |reported| {
            if helpdesk_needed {
                let _ = crate::jailed::maintain_helpdesk(&home, &admitted, clock());
            }
            if let Some(retention) = retention {
                retention.run(clock(), reported);
            }
        },
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct WakeOutcome {
    feedback_due: bool,
    sweep: bool,
}

/// Sweep- and nightly-tied work owned by the run loop. Shared between minute
/// rounds and early notice-driven rounds so whichever round consumes a due
/// sweep or nightly occurrence starts the work tied to it.
struct ScheduledWakeWork {
    feedback_retirement_cursor: Option<(String, String)>,
    feedback_curation: DeferredPass<()>,
    email_responder_sweep: DeferredPass<()>,
    adhoc_turns: DeferredPass<()>,
}

impl ScheduledWakeWork {
    fn new() -> Self {
        Self {
            feedback_retirement_cursor: None,
            feedback_curation: DeferredPass::Idle(()),
            email_responder_sweep: DeferredPass::Idle(()),
            adhoc_turns: DeferredPass::Idle(()),
        }
    }

    fn apply(
        &mut self,
        cx: &RunnerContext<'_>,
        admitted: &Arc<Admitted>,
        clock: &Arc<dyn Fn() -> Timestamp + Send + Sync>,
        feedback_stop: &Arc<std::sync::atomic::AtomicBool>,
        quota_watch: Option<&_capacity_watch::Worker>,
        outcome: WakeOutcome,
    ) {
        if outcome.sweep {
            crate::keyed::maintain_obsolete_feedback_starts(
                cx.home,
                cx.env,
                &cx.wiring.runtimes,
                clock(),
                crate::keyed::FeedbackRetirementSeek::Cursor(&mut self.feedback_retirement_cursor),
            );
        }
        let curation = std::mem::replace(&mut self.feedback_curation, DeferredPass::Idle(()));
        self.feedback_curation =
            curate_feedback(cx, clock, feedback_stop, outcome.feedback_due, curation);
        let email = std::mem::replace(&mut self.email_responder_sweep, DeferredPass::Idle(()));
        self.email_responder_sweep =
            sweep_email_responders(cx, admitted, clock, outcome.sweep, email);
        let adhoc = std::mem::replace(&mut self.adhoc_turns, DeferredPass::Idle(()));
        self.adhoc_turns = reconcile_adhoc_turns(quota_watch, outcome.sweep, adhoc);
    }
}

struct EarlyRoundContext<'a> {
    cx: &'a RunnerContext<'a>,
    state: &'a RunnerState,
    clock: &'a Arc<dyn Fn() -> Timestamp + Send + Sync>,
    admitted: &'a Arc<Admitted>,
    considered: &'a [Considered],
    outside_gate: &'a instrukt_outside::Gate,
    platform: Option<&'a EventPlatform>,
    owed: &'a OwedSources,
    host_admission: crate::host_resources::HostResourceAdmission,
    feedback_stop: &'a Arc<std::sync::atomic::AtomicBool>,
    quota_watch: Option<&'a _capacity_watch::Worker>,
}

/// Executes an early notice-driven round and dispatches any sweep- or
/// nightly-tied work consumed by its `WakeOutcome`.
fn execute_early_round(
    early: EarlyRoundContext<'_>,
    invocation: crate::keyed::RuntimeInvocation,
    service_start: &mut bool,
    scheduled_work: &mut ScheduledWakeWork,
) -> Result<WakeOutcome, RunnerError> {
    let result = wake(
        early.cx,
        early.state,
        (early.clock)(),
        early.clock.as_ref(),
        early.admitted,
        early.considered,
        early.outside_gate,
        early.platform,
        WakeMode {
            drain: false,
            service_start: *service_start,
            owed: early.owed,
            host_admission: early.host_admission,
        },
        &invocation,
    );
    drop(invocation);
    let outcome = match result {
        Ok(outcome) => {
            *service_start = false;
            scheduled_work.apply(
                early.cx,
                early.admitted,
                early.clock,
                early.feedback_stop,
                early.quota_watch,
                outcome,
            );
            Ok(outcome)
        }
        Err(err) => {
            scheduled_work.apply(
                early.cx,
                early.admitted,
                early.clock,
                early.feedback_stop,
                early.quota_watch,
                WakeOutcome::default(),
            );
            Err(err)
        }
    };
    if !early.cx.meter.is_empty() {
        let flush_now = (early.clock)();
        crate::outside_calls::record_handover(early.cx.home, early.cx.meter.drain(), flush_now);
        crate::outside_calls::notify_nearing_allowances(
            early.cx.home,
            early.admitted.global(),
            early.cx.env,
            early.cx.wiring.company.as_deref(),
            flush_now,
        );
    }
    outcome
}

/// Single-flight nightly product feedback curation pass off the run loop's
/// wake path. Never starts a second pass while one is still running.
fn curate_feedback(
    cx: &RunnerContext<'_>,
    clock: &Arc<dyn Fn() -> Timestamp + Send + Sync>,
    stop: &Arc<std::sync::atomic::AtomicBool>,
    due: bool,
    pass: DeferredPass<()>,
) -> DeferredPass<()> {
    if let Err(running) = pass.settled("feedback_curation_thread_ended") {
        return running;
    }
    if !due {
        return DeferredPass::Idle(());
    }
    let home = cx.home.clone();
    let env = cx.env.clone();
    let wiring = cx.wiring.clone();
    let clock = Arc::clone(clock);
    let meter = cx.meter.clone();
    let stop = Arc::clone(stop);
    DeferredPass::start(
        "feedback-curation",
        "feedback_curation_unstarted",
        (),
        move |()| {
            let stop_check = || stop.load(std::sync::atomic::Ordering::SeqCst);
            if let Err(error) = crate::feedback::run_curation_pass(
                &home,
                &env,
                &wiring,
                Arc::clone(&clock),
                &meter,
                &stop_check,
            ) {
                tracing::warn!(event = "feedback_curation_failed", %error);
            }
            if !meter.is_empty() {
                crate::outside_calls::record_handover(&home, meter.drain(), clock());
            }
        },
    )
}

/// Single-flight inbound email responder sweep off the run loop's wake path,
/// running on the existing runner sweep cadence when any admitted company
/// enables `email_responders`.
fn sweep_email_responders(
    cx: &RunnerContext<'_>,
    admitted: &Arc<Admitted>,
    clock: &Arc<dyn Fn() -> Timestamp + Send + Sync>,
    due: bool,
    pass: DeferredPass<()>,
) -> DeferredPass<()> {
    if let Err(running) = pass.settled("email_responder_sweep_thread_ended") {
        return running;
    }
    let has_enabled = admitted
        .companies()
        .iter()
        .any(|c| c.email_responders.iter().any(|r| r.enabled));
    let Some(company) = cx.wiring.company.clone() else {
        return DeferredPass::Idle(());
    };
    if !due || !has_enabled {
        return DeferredPass::Idle(());
    }
    let home = cx.home.clone();
    let env = cx.env.clone();
    let admitted = Arc::clone(admitted);
    let screening = cx.wiring.screening.clone();
    let meter = cx.meter.clone();
    let clock = Arc::clone(clock);
    DeferredPass::start(
        "email-responder-sweep",
        "email_responder_sweep_unstarted",
        (),
        move |()| {
            let now = clock();
            if let Err(error) = company.sweep_email_responders(
                &home,
                &env,
                &admitted,
                screening.as_ref(),
                &meter,
                now,
            ) {
                tracing::warn!(event = "email_responder_sweep_failed", %error);
            }
            if !meter.is_empty() {
                crate::outside_calls::record_handover(&home, meter.drain(), clock());
            }
        },
    )
}

/// Single-flight reconciliation of ad hoc turn endings off the run loop's wake
/// path. A sweep that finds the last one still running is owed to the next.
fn reconcile_adhoc_turns(
    watch: Option<&_capacity_watch::Worker>,
    swept: bool,
    pass: DeferredPass<()>,
) -> DeferredPass<()> {
    let Some(watch) = watch else {
        return pass;
    };
    if swept {
        watch.owe_adhoc_sweep();
    }
    if let Err(running) = pass.settled("adhoc_turns_thread_ended") {
        return running;
    }
    let reconcile = watch.adhoc_reconciliation();
    DeferredPass::start("adhoc-turns", "adhoc_turns_unstarted", (), move |()| {
        reconcile();
    })
}

struct EventPlatform {
    transport: Arc<EventTransport>,
    runtime: ConsumerRuntime,
    wakeups: tokio::sync::mpsc::Receiver<()>,
    notices: consumers::ChangeNoticeBox,
    intake: Arc<crate::webhooks::WebhookIntake>,
}

impl EventPlatform {
    /// Starts the retained consumers and, beside them, the reader of webhook
    /// deliveries, which publishes what they read.
    fn start(
        &self,
        clock: &Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> Result<consumers::ConsumerWorkers, consumers::ConsumerError> {
        let mut workers = self.runtime.start(Arc::clone(clock))?;
        let (runtime, intake) = (self.runtime.clone(), Arc::clone(&self.intake));
        let prepared = std::sync::atomic::AtomicBool::new(false);
        workers.host("webhook-intake".into(), move || {
            use std::sync::atomic::Ordering::Relaxed;
            // A reader sees what is published once it exists, so the cluster
            // stream's readers come before the first delivery.
            if !prepared.load(Relaxed) {
                if !runtime.prepare_scope(EventScope::Cluster) {
                    return false;
                }
                prepared.store(true, Relaxed);
            }
            match intake.pass(Some(consumers::RECOVERY_SWEEP)) {
                Ok(pass) => pass == crate::webhooks::Pass::Done,
                Err(error) => {
                    tracing::warn!(event = "webhook_intake_failed", %error);
                    false
                }
            }
        })?;
        Ok(workers)
    }
}

/// The event platform of an admitted generation: none while event responses
/// are not admitted on this machine. The gate guarantees the transport is
/// configured whenever they are.
fn event_platform(
    cx: &RunnerContext<'_>,
    state: &RunnerState,
    admitted: &Admitted,
    hosted_connectors: bool,
) -> Result<Option<EventPlatform>, RunnerError> {
    if !admitted.events_admitted() {
        return Ok(None);
    }
    let transport = Arc::new(EventTransport::from_config(admitted.global())?);
    let computer = instrukt_core::machine::machine_id(cx.home)?;
    let (wakeup, wakeups) = tokio::sync::mpsc::channel(1);
    let notices = consumers::ChangeNoticeBox::default();
    let runtime = ConsumerRuntime::new(
        state.clone(),
        Arc::clone(&transport),
        computer.as_str(),
        consumers::runner_consumers(
            cx.home,
            state,
            wakeup,
            cx.wiring
                .work
                .as_ref()
                .map(|work| Arc::clone(&work.bindings)),
            Some(consumers::OperatorAlertDelivery {
                env: cx.env.clone(),
                company: cx.wiring.company.clone(),
            }),
            notices.clone(),
            hosted_connectors,
        )?,
    )?;
    Ok(Some(EventPlatform {
        intake: Arc::new(crate::webhooks::WebhookIntake::new(
            state.clone(),
            Arc::clone(&transport),
            computer.as_str(),
        )),
        transport,
        runtime,
        wakeups,
        notices,
    }))
}

/// Transient in-process owed GitHub reads for one project, retained across
/// wakes of a long-lived `instrukt run` process when a read could not finish.
#[derive(Debug, Default)]
pub(crate) struct ProjectOwedSources {
    pub(crate) ci_commits: std::collections::BTreeSet<instrukt_core::ids::CommitSha>,
    pub(crate) review_listing: bool,
    pub(crate) dependency_listing: bool,
    pub(crate) coreview_pulls: std::collections::BTreeSet<u64>,
    pub(crate) proposals: bool,
    pub(crate) sweep: bool,
    pub(crate) review_readiness_unmet: bool,
    /// GitHub refused a CI read: the service's rounds ask again after the
    /// next sweep did.
    pub(crate) ci_refused: bool,
    /// As `ci_refused`, for the open pull-request listing.
    pub(crate) listing_refused: bool,
    /// Pending `github.ping` hook-proof refresh retained if a round could not
    /// observe `main`.
    pub(crate) ping: bool,
    /// Ephemeral webhook lost-delivery recovery state for this project.
    pub(crate) webhook_recovery: DeliveryRecoveryState,
}

impl ProjectOwedSources {
    fn is_empty(&self) -> bool {
        self.ci_commits.is_empty()
            && !self.review_listing
            && !self.dependency_listing
            && self.coreview_pulls.is_empty()
            && !self.proposals
            && !self.sweep
            && !self.review_readiness_unmet
            && !self.ci_refused
            && !self.listing_refused
            && !self.ping
            && self.webhook_recovery.is_empty()
    }

    /// Notes a CI read that failed. A refusal stands until the next sweep:
    /// a later failure that passes by itself says nothing of it.
    fn ci_failed(&mut self, refused: bool) {
        self.ci_refused |= refused;
    }

    /// Keeps the CI reads of `wanted` owed to the next round, but for those
    /// that were only awaited: the next round decides on them afresh.
    fn owe_ci(
        &mut self,
        wanted: std::collections::BTreeSet<instrukt_core::ids::CommitSha>,
        awaited: &std::collections::BTreeSet<instrukt_core::ids::CommitSha>,
    ) {
        self.ci_commits
            .extend(wanted.into_iter().filter(|sha| !awaited.contains(sha)));
    }

    /// Whether a sweep of the project's review sources is done. A pull request
    /// whose co-review input is still owed is kept by its number, so it
    /// repeats its own read and not the whole sweep.
    pub(crate) fn review_sweep_finished(&self) -> bool {
        !self.review_listing && !self.proposals
    }

    /// Keeps the co-review reads of `pulls` owed to the next round after
    /// `failure`, or leaves them to the next sweep when only a repair can end
    /// it: a sweep observes every open pull request.
    pub(crate) fn coreview_failed(
        &mut self,
        pulls: impl IntoIterator<Item = u64>,
        failure: &crate::interfaces::CoreviewFailure,
    ) {
        for pull in pulls {
            match failure {
                crate::interfaces::CoreviewFailure::Unready(_) => {
                    self.coreview_pulls.remove(&pull);
                }
                crate::interfaces::CoreviewFailure::Unfinished(_) => {
                    self.coreview_pulls.insert(pull);
                }
            }
        }
    }

    pub(crate) fn retain_review_notices(
        &mut self,
        notices: &consumers::ProjectNotices,
        sweep: bool,
    ) {
        if !notices.pull_requests.is_empty() {
            self.review_listing = true;
            self.proposals = true;
        }
        self.coreview_pulls
            .extend(notices.review_pulls.iter().copied());
        self.coreview_pulls.extend(notices.issues.iter().copied());
        if sweep {
            self.sweep = true;
        }
    }

    pub(crate) fn retain_notices(&mut self, notices: &consumers::ProjectNotices, sweep: bool) {
        self.ci_commits.extend(notices.commits.iter().cloned());
        if !notices.pull_requests.is_empty() {
            self.dependency_listing = true;
        }
        self.ping |= notices.ping;
        self.retain_review_notices(notices, sweep);
    }
}

/// Process-local owed GitHub reads keyed by project.
///
/// Reflection numbers and reflection sweep flags are held in their own locks
/// because `dispatch_project` runs concurrently with `EventWake` in `wake`.
#[derive(Debug, Default)]
struct OwedSources {
    github: std::sync::Mutex<
        std::collections::BTreeMap<instrukt_core::ids::ProjectSlug, ProjectOwedSources>,
    >,
    reflection: std::sync::Mutex<
        std::collections::BTreeMap<
            instrukt_core::ids::ProjectSlug,
            std::collections::BTreeSet<u64>,
        >,
    >,
    reflection_sweep: std::sync::Mutex<std::collections::BTreeSet<instrukt_core::ids::ProjectSlug>>,
}

impl OwedSources {
    fn take_project(&self, project: &instrukt_core::ids::ProjectSlug) -> ProjectOwedSources {
        self.github
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(project)
            .unwrap_or_default()
    }

    fn put_project(&self, project: instrukt_core::ids::ProjectSlug, owed: ProjectOwedSources) {
        if owed.is_empty() {
            return;
        }
        self.github
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(project, owed);
    }

    fn retain_mailbox(&self, mailbox: &consumers::ChangeNoticeBox) {
        for (project, notices) in mailbox.take_all() {
            let mut owed = self.take_project(&project);
            owed.retain_notices(&notices, false);
            self.put_project(project.clone(), owed);
            let mut reflection = std::collections::BTreeSet::new();
            reflection.extend(notices.issues.iter().copied());
            reflection.extend(notices.pull_requests.iter().copied());
            reflection.extend(notices.review_pulls.iter().copied());
            self.put_reflection(project, reflection);
        }
    }

    fn take_reflection(
        &self,
        project: &instrukt_core::ids::ProjectSlug,
    ) -> std::collections::BTreeSet<u64> {
        self.reflection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(project)
            .unwrap_or_default()
    }

    fn put_reflection(
        &self,
        project: instrukt_core::ids::ProjectSlug,
        numbers: std::collections::BTreeSet<u64>,
    ) {
        if numbers.is_empty() {
            return;
        }
        self.reflection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(project)
            .or_default()
            .extend(numbers);
    }

    fn take_reflection_sweep(&self, project: &instrukt_core::ids::ProjectSlug) -> bool {
        self.reflection_sweep
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(project)
    }

    fn put_reflection_sweep(&self, project: instrukt_core::ids::ProjectSlug) {
        self.reflection_sweep
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(project);
    }
}

/// Invocation-specific flags distinguishing a bounded `tick` from the
/// long-lived `run` loop's first and subsequent wakes.
#[derive(Debug, Clone, Copy)]
struct WakeMode<'a> {
    drain: bool,
    service_start: bool,
    owed: &'a OwedSources,
    host_admission: crate::host_resources::HostResourceAdmission,
}

/// One wake at `now`, the moment it began; `clock` is read again only by
/// the GitHub pass's credential issuance and its failure records.
#[allow(
    clippy::too_many_arguments,
    reason = "the tick and the run loop each borrow these independent inputs from their own \
              state; a struct built only to call `wake` would rename the list, not shorten it"
)]
fn wake(
    cx: &RunnerContext<'_>,
    state: &RunnerState,
    now: Timestamp,
    clock: &(dyn Fn() -> Timestamp + Sync),
    admitted: &Admitted,
    considered: &[Considered],
    outside_gate: &instrukt_outside::Gate,
    platform: Option<&EventPlatform>,
    mode: WakeMode<'_>,
    invocation: &crate::keyed::RuntimeInvocation,
) -> Result<WakeOutcome, RunnerError> {
    let WakeMode {
        drain,
        service_start,
        owed,
        host_admission,
    } = mode;
    let previous = ticks::last_wakeup(state)?;
    let feedback_due = crate::timing::feedback_due(previous, now, cx.tz).is_some();
    let cadence = admitted.global().runner_sweep()?;
    let sweep = ticks::sweep_due(ticks::last_sweep(state)?, now, cadence, service_start);
    let scheduled_envelopes =
        scheduled_company_procedure_envelopes(cx.home, admitted, previous, now, cx.tz)?;
    let choices = crate::role_choices::RoleChoices::observe(cx.home, admitted)?;
    let accounts = crate::agents::Accounts::load(cx.home).unwrap_or_else(|error| {
        tracing::warn!(event = "account_quota_unread", %error);
        None
    });
    ticks::record_wakeup_with_events(
        state,
        now,
        &scheduled_envelopes,
        choices.as_ref(),
        accounts.as_ref(),
    )?;
    let dispatch_cx = DispatchContext {
        invocation,
        home: cx.home,
        env: cx.env,
        runtimes: &cx.wiring.runtimes,
        company: cx.wiring.company.as_deref(),
        now,
        tz: cx.tz,
        previous_wake: previous,
        state,
        host_admission,
    };
    let maintenance_cx = crate::maintenance::EvalContext::new(
        cx.home,
        state,
        admitted.global(),
        now,
        crate::maintenance::AnnouncePolicy::DeferToWake,
    );
    // Observe once before dispatch so all local readers see an integrated revision.
    // Synchronization is independent of event-module enablement; when canonical main
    // advances while active manual holds exist, emit `runner.attention.main_advanced`.
    let mut mains = std::collections::BTreeMap::new();
    for considered in considered {
        let project = &considered.project;
        match sources::observe_main_gated(&project.root, outside_gate) {
            sources::MainObserveOutcome::Observed(observed) => {
                match sources::synchronize_main(&project.root, &observed) {
                    Ok(sync) => {
                        crate::maintenance::evaluate(
                            &maintenance_cx,
                            crate::maintenance::UpkeepArea::Checkout,
                            Some(&project.slug),
                            crate::maintenance::UpkeepObservation::Clear,
                        );
                        if let sources::MainSyncOutcome::Advanced { previous, head } = sync
                            && considered.events
                            && considered.todos
                            && let Some(work) = &cx.wiring.work
                            && let Err(error) = crate::fleet_attention::main_advanced(
                                cx.home,
                                state,
                                work.fleet.as_ref(),
                                &project.slug,
                                &previous,
                                &head,
                                now,
                            )
                        {
                            tracing::warn!(
                                event = "fleet_attention_main_advanced_failed",
                                project = %project.slug,
                                head = %head,
                                error = %error,
                            );
                        }
                    }
                    Err(error) => {
                        tracing::warn!(event = "canonical_checkout_sync_failed", project = %project.slug, error = %error);
                        if let Some(obs) = crate::maintenance::observe_checkout_sync_error(
                            &project.slug,
                            &project.root,
                            &observed,
                            &error,
                        ) {
                            crate::maintenance::evaluate(
                                &maintenance_cx,
                                crate::maintenance::UpkeepArea::Checkout,
                                Some(&project.slug),
                                obs,
                            );
                        }
                    }
                }
                mains.insert(project.slug.clone(), observed);
            }
            sources::MainObserveOutcome::Waiting { error } => {
                if let Some(error) = error {
                    tracing::warn!(event = "main_unobservable", project = %project.slug, error = %error);
                }
            }
            sources::MainObserveOutcome::Defect(error) => {
                tracing::warn!(event = "main_unobservable", project = %project.slug, error = %error);
                if let Some(obs) = crate::maintenance::observe_checkout_remote_defect(
                    &project.slug,
                    &project.root,
                    &error,
                ) {
                    crate::maintenance::evaluate(
                        &maintenance_cx,
                        crate::maintenance::UpkeepArea::Checkout,
                        Some(&project.slug),
                        obs,
                    );
                }
            }
        }
        crate::maintenance::observe_project_hooks(&maintenance_cx, considered);
    }
    crate::maintenance::observe_installation(&maintenance_cx);
    // On a bounded tick, take webhook deliveries and then drain cluster retained
    // consumers before event sources and todo dispatch run, so that change
    // notices delivered while no runner was active are picked up in the same tick.
    if drain
        && let Some(platform) = platform
        && platform.runtime.prepare_scope(EventScope::Cluster)
    {
        if let Err(error) = platform.intake.pass(None) {
            tracing::warn!(event = "webhook_intake_failed", %error);
        }
        platform.runtime.drain_scope(EventScope::Cluster, now);
    }
    let round_notices = platform
        .map(|platform| platform.notices.take_all())
        .unwrap_or_default();
    if !round_notices.is_empty() {
        tracing::debug!(
            event = "change_notices_taken",
            projects = round_notices.len(),
            commits = round_notices
                .values()
                .map(|n| n.commits.len())
                .sum::<usize>(),
            pull_requests = round_notices
                .values()
                .map(|n| n.pull_requests.len())
                .sum::<usize>(),
            review_pulls = round_notices
                .values()
                .map(|n| n.review_pulls.len())
                .sum::<usize>(),
            issues = round_notices
                .values()
                .map(|n| n.issues.len())
                .sum::<usize>(),
        );
    }
    let agreed_ingress = admitted.global().agreed_ingress();
    let ingress_url = agreed_ingress
        .as_ref()
        .and_then(|agreed| agreed.url.clone());
    let this_computer = instrukt_core::machine::existing_machine_id(cx.home)
        .ok()
        .flatten();
    let is_reacting_computer = agreed_ingress
        .as_ref()
        .is_some_and(|agreed| this_computer.as_ref() == Some(&agreed.reacting));
    let events_admitted = admitted.events_admitted();
    std::thread::scope(|threads| -> Result<(), RunnerError> {
        let events = threads.spawn(|| {
            EventWake {
                cx,
                state,
                clock,
                now,
                considered,
                mains: &mains,
                outside_gate,
                platform,
                drain,
                sweep,
                events_admitted,
                ingress_url: ingress_url.as_deref(),
                is_reacting_computer,
                notices: &round_notices,
                owed,
            }
            .run()
        });
        for considered in considered {
            let project = &considered.project;
            if considered.todos && code_on_github(cx.home, considered) {
                // Dispatching one project can take many minutes. What waits
                // for a session is handed over before each, so no pass of
                // new work holds it back.
                if let Err(error) = deliver(cx, state, clock(), invocation) {
                    tracing::error!(event = "runner_delivery_failed", %error);
                }
                let mut noticed = owed.take_reflection(&project.slug);
                let reflection_sweep_owed = owed.take_reflection_sweep(&project.slug);
                if let Some(project_notices) = round_notices.get(&project.slug) {
                    noticed.extend(project_notices.issues.iter().copied());
                    noticed.extend(project_notices.pull_requests.iter().copied());
                    noticed.extend(project_notices.review_pulls.iter().copied());
                }
                let run_reflection_sweep = sweep || reflection_sweep_owed;
                let scope = if run_reflection_sweep {
                    crate::interfaces::ReflectionScope::Sweep
                } else {
                    crate::interfaces::ReflectionScope::Notices(noticed.clone())
                };
                let outcome = dispatch::dispatch_project(
                    &dispatch_cx,
                    &considered.config,
                    cx.wiring,
                    project,
                    &scope,
                );
                if outcome.reflection_incomplete {
                    owed.put_reflection(project.slug.clone(), noticed);
                    if run_reflection_sweep {
                        owed.put_reflection_sweep(project.slug.clone());
                    }
                }
            }
        }
        events
            .join()
            .map_err(|_| RunnerError::EventWorkerPanicked)?
    })?;
    // Record the global sweep cadence whenever a sweep round ran so one
    // project's failure never forces healthy projects to sweep every round;
    // unfinished projects retain their own per-project retry in `owed`.
    if sweep {
        ticks::record_sweep(state, now)?;
    }
    let log = DbEventLog::new(state.clone(), now);
    if let Some(platform) = platform {
        publish_pending_scopes(platform, &log, false, drain, now)?;
    }
    deliver(cx, state, clock(), invocation)?;
    tracing::debug!(event = "runner_wakeup_done", at = %now, sweep, feedback_due);
    Ok(WakeOutcome {
        feedback_due,
        sweep,
    })
}

/// Evaluates every enabled committed `company.yaml` scheduled procedure across
/// admitted company homes (independently of `modules.todos` and
/// `runner.autostart`) whenever `runner.runtime` is configured, returning due
/// `runner.company_procedure_due` envelopes to append in the wake transaction.
fn scheduled_company_procedure_envelopes(
    home: &Home,
    admitted: &Admitted,
    previous_wake: Option<Timestamp>,
    now: Timestamp,
    host_tz: &TimeZone,
) -> Result<Vec<crate::events::EventEnvelope>, RunnerError> {
    if !admitted.global().runner_runtime_configured()? {
        return Ok(Vec::new());
    }
    let has_enabled = admitted.companies().iter().any(|company| {
        company
            .procedures
            .iter()
            .any(|entry| entry.enabled && entry.schedule.is_some())
    });
    if !has_enabled {
        return Ok(Vec::new());
    }
    let computer = instrukt_core::machine::machine_id(home)?.to_string();
    let mut envelopes = Vec::new();
    for company in admitted.companies() {
        let (tz, tz_name) = match company.timezone.as_deref() {
            Some(name) => match instrukt_core::cron::parse_iana_timezone(name) {
                Ok(tz) => (tz, name.to_owned()),
                Err(error) => {
                    tracing::warn!(
                        event = "company_scheduled_timezone_invalid",
                        company = %company.name,
                        timezone = name,
                        error = %error,
                    );
                    continue;
                }
            },
            None => (
                host_tz.clone(),
                host_tz.iana_name().unwrap_or("local").to_owned(),
            ),
        };
        for entry in company.procedures.iter().filter(|entry| entry.enabled) {
            let Some(schedule) = entry.schedule.as_deref() else {
                continue;
            };
            let Some((occurrence, catch_up)) = crate::timing::company_procedure_due(
                schedule,
                entry.catch_up.unwrap_or_default(),
                previous_wake,
                now,
                &tz,
            ) else {
                continue;
            };
            let local_time = occurrence.to_zoned_datetime(tz.clone()).to_string();
            let fact = crate::events::CompanyProcedureDue {
                company: company.name.clone(),
                entry_key: entry.key.clone(),
                procedure: entry.procedure.clone(),
                role: entry.role.clone(),
                occurrence,
                timezone: tz_name.clone(),
                local_time,
                catch_up,
            };
            let context = crate::events::EmissionContext {
                source: computer.clone(),
                time: now,
                project_owner: crate::events::EventHomeOwner::Company(company.name.clone()),
                caller_session: None,
            };
            match fact.envelope(&context) {
                Ok(envelope) => envelopes.push(envelope),
                Err(error) => tracing::warn!(
                    event = "company_scheduled_event_failed",
                    company = %company.name,
                    entry = %entry.key,
                    procedure = %entry.procedure,
                    error = %error,
                ),
            }
        }
    }
    Ok(envelopes)
}

/// The delivery part of a wake: hands what is pending to its sessions and
/// settles what they took. A wake runs it before each project's dispatch and
/// after the last; the run loop also runs it alone when an activation is
/// accepted (`procedure-event-delivery`). `now` is the time of this
/// hand-over, which a long wake leaves far behind its own start.
fn deliver(
    cx: &RunnerContext<'_>,
    state: &RunnerState,
    now: Timestamp,
    invocation: &crate::keyed::RuntimeInvocation,
) -> Result<(), RunnerError> {
    let runtime = Configuration::load_global(cx.home)?.runner_runtime()?;
    let adapter = cx.wiring.runtimes.adapter(runtime.name(), cx.env)?;
    // Before anything is handed over: a message would start a run on what the
    // session is to leave, and a runtime can refuse a change during a run.
    let work = cx.wiring.work.as_ref().map(|work| work.bindings.as_ref());
    if let Err(error) = crate::reselection::apply(invocation, adapter.as_ref(), work, now) {
        tracing::warn!(event = "session_selection_failed", %error);
    }
    if let Err(error) = standing::deliver_pending(invocation, cx.env, &cx.wiring.runtimes, now) {
        tracing::warn!(event="standing_delivery_failed",error=%error);
    }
    if let Err(error) = crate::_attention::approvals(invocation, adapter.as_ref(), now) {
        tracing::warn!(event="approval_attention_failed",error=%error);
    }
    let mention_gate = cx
        .wiring
        .work
        .as_ref()
        .zip(cx.wiring.workflow.as_ref())
        .map(
            |(work_ports, workflow)| crate::_mention_dispatch::RunnerMentionGate {
                home: cx.home,
                work: work_ports,
                workflow: workflow.as_ref(),
            },
        );
    let task_gate = cx
        .wiring
        .work
        .as_ref()
        .zip(cx.wiring.workflow.as_ref())
        .map(
            |(work_ports, workflow)| crate::_task_dispatch::RunnerTaskGate {
                home: cx.home,
                env: cx.env,
                state,
                company: cx.wiring.company.as_deref(),
                work: work_ports,
                workflow: workflow.as_ref(),
            },
        );
    if let Err(error) = crate::inputs::pump_all(
        invocation,
        adapter.as_ref(),
        work,
        crate::inputs::PumpGates {
            mention: mention_gate
                .as_ref()
                .map(|gate| gate as &dyn crate::inputs::MentionDeliveryGate),
            task: task_gate
                .as_ref()
                .map(|gate| gate as &dyn crate::inputs::TaskDeliveryGate),
        },
        now,
    ) {
        tracing::warn!(event="pending_input_failed",error=%error);
    }
    if let Err(error) = crate::_attention::settle_approvals(state) {
        tracing::warn!(event="approval_settlement_failed",error=%error);
    }
    if let Err(error) = standing::settle(state, now) {
        tracing::warn!(event="standing_settlement_failed",error=%error);
    }
    Ok(())
}

struct EventWake<'a, 'cx> {
    cx: &'a RunnerContext<'cx>,
    state: &'a RunnerState,
    /// The operator's clock, read again where an answer's time matters.
    clock: &'a (dyn Fn() -> Timestamp + Sync),
    now: Timestamp,
    considered: &'a [Considered],
    mains:
        &'a std::collections::BTreeMap<instrukt_core::ids::ProjectSlug, sources::MainObservation>,
    outside_gate: &'a instrukt_outside::Gate,
    platform: Option<&'a EventPlatform>,
    drain: bool,
    sweep: bool,
    events_admitted: bool,
    ingress_url: Option<&'a str>,
    is_reacting_computer: bool,
    notices:
        &'a std::collections::BTreeMap<instrukt_core::ids::ProjectSlug, consumers::ProjectNotices>,
    owed: &'a OwedSources,
}

fn publish_pending_scopes(
    platform: &EventPlatform,
    log: &DbEventLog,
    local_prepared: bool,
    drain: bool,
    now: Timestamp,
) -> Result<(), RunnerError> {
    let pending = log.unconfirmed().map_err(TransportError::Log)?;
    let has_local = pending.iter().any(|entry| entry.scope == EventScope::Local);
    let has_cluster = pending
        .iter()
        .any(|entry| entry.scope == EventScope::Cluster);
    let mut ready = Vec::with_capacity(2);
    if local_prepared || (has_local && platform.runtime.prepare_scope(EventScope::Local)) {
        ready.push(EventScope::Local);
    }
    if has_cluster && platform.runtime.prepare_scope(EventScope::Cluster) {
        ready.push(EventScope::Cluster);
    }
    if !pending.is_empty() && !ready.is_empty() {
        platform.transport.publish_pending_for(log, &ready)?;
    }
    if drain {
        if local_prepared || has_local {
            platform.runtime.drain_scope(EventScope::Local, now);
        }
        if has_cluster && ready.contains(&EventScope::Cluster) {
            platform.runtime.drain_scope(EventScope::Cluster, now);
        }
    }
    Ok(())
}

impl EventWake<'_, '_> {
    fn run(self) -> Result<(), RunnerError> {
        let log = DbEventLog::new(self.state.clone(), self.now);
        let ready_local = self
            .platform
            .is_none_or(|platform| platform.runtime.prepare_scope(EventScope::Local));
        for project in self.considered.iter().filter(|project| project.events) {
            self.read_sources(&log, project);
        }
        if let Err(error) = standing::observe_waiting(
            self.cx.home,
            self.cx.env,
            &self.cx.wiring.runtimes,
            self.state,
            self.now,
        ) {
            tracing::warn!(event = "standing_wait_observation_failed", error = %error);
        }
        if let Some(platform) = self.platform {
            publish_pending_scopes(platform, &log, ready_local, self.drain, self.now)?;
        }
        Ok(())
    }

    /// Reads one project's event sources and appends what they found.
    fn read_sources(&self, log: &DbEventLog, considered: &Considered) {
        let remote_main = self
            .mains
            .get(&considered.project.slug)
            .and_then(|observed| observed.remote_main.as_ref());
        read_upstream(self.state, log, considered, remote_main, self.now);
        let empty_notices = consumers::ProjectNotices::default();
        let notices = self
            .notices
            .get(&considered.project.slug)
            .unwrap_or(&empty_notices);
        let mut owed = self.owed.take_project(&considered.project.slug);
        let effective_sweep = self.sweep || std::mem::take(&mut owed.sweep);
        if let Some(observed) = self.mains.get(&considered.project.slug) {
            let gate_hold = check_local_candidate_gate_holds(self.cx, log, considered, observed);
            let mut trigger = _github_pass::RoundTrigger {
                service: !self.drain,
                sweep: effective_sweep,
                notices,
                owed: &mut owed,
            };
            let completed = _github_pass::github_pass(
                self.cx,
                &_github_pass::PassRuntime {
                    state: self.state,
                    log,
                    gate: self.outside_gate,
                    clock: self.clock,
                    events_admitted: self.events_admitted,
                    ingress_url: self.ingress_url,
                    is_reacting_computer: self.is_reacting_computer,
                },
                considered,
                _github_pass::CandidateObservation {
                    observed,
                    gate_hold,
                },
                &mut trigger,
            );
            if effective_sweep && !completed {
                owed.sweep = true;
            }
        } else {
            // Main observation did not complete (waiting or defect): retain
            // taken notices and any unfinished sweep for this project's next
            // observable round; no GitHub call runs while main stays absent.
            owed.retain_notices(notices, effective_sweep);
        }
        self.owed.put_project(considered.project.slug.clone(), owed);
    }
}

/// `considered` without the todos and the automatic review of a project this
/// computer leaves to the one that keeps its list.
fn with_their_keeper(home: &Home, mut considered: Vec<Considered>) -> Vec<Considered> {
    for project in &mut considered {
        let slug = &project.project.slug;
        let elsewhere = instrukt_core::todo_lists::left_to_keeper(home, &project.config, slug)
            .unwrap_or_else(|error| {
                tracing::warn!(event = "todo_list_keeper_unread", project = %slug, %error);
                true
            });
        project.todos &= !elsewhere;
        project.review &= !elsewhere;
        project.contributor_intake &= !elsewhere;
    }
    considered
}

/// Whether the considered project's code is on GitHub: todos need it
/// there, and a project whose code is not gets no todo pickup
/// (`work-dispatch`, "Execution contract").
fn code_on_github(home: &Home, considered: &Considered) -> bool {
    let project = &considered.project;
    let host = github::api_url(home)
        .map_err(|err| err.to_string())
        .and_then(|api_url| {
            github::code_host(&considered.config, &api_url, &project.root)
                .map_err(|err| err.to_string())
        });
    match host {
        Ok(github::CodeHost::GitHub { .. }) => true,
        Ok(github::CodeHost::Elsewhere { reason }) => {
            tracing::info!(
                event = "todos_need_github",
                project = %project.slug,
                reason = %reason,
                "the project's code is not on GitHub; no todo pickup"
            );
            false
        }
        Err(err) => {
            tracing::warn!(event = "code_host_unresolved", project = %project.slug, error = %err);
            false
        }
    }
}

/// Evaluates local candidate gate holds (revised change requests and
/// unsatisfied pull-request owner gates) on every project with an active
/// candidate regardless of `review.automatic`, with zero network I/O.
fn check_local_candidate_gate_holds(
    cx: &RunnerContext<'_>,
    log: &DbEventLog,
    considered: &Considered,
    observed: &sources::MainObservation,
) -> Option<crate::events::GateHoldCause> {
    let candidate = observed.candidate.as_ref()?;
    let port = cx.wiring.review.as_ref()?;
    let owner_approval_required = match considered.config.review_owner_approval() {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(
                event = "candidate_gate_holds_config_unreadable",
                project = %considered.project.slug,
                error = %error
            );
            return Some(crate::events::GateHoldCause::OwnerGate);
        }
    };
    let holds =
        match port.candidate_gate_holds(&considered.project, candidate, owner_approval_required) {
            Ok(holds) => holds,
            Err(error) => {
                tracing::warn!(
                    event = "candidate_gate_holds_unreadable",
                    project = %considered.project.slug,
                    candidate = %candidate,
                    error = %error
                );
                // Fail closed so a candidate is never promoted while local git/db
                // state cannot answer gate holds.
                return Some(crate::events::GateHoldCause::OwnerGate);
            }
        };
    if holds.is_empty() {
        return None;
    }
    let cause = if holds
        .iter()
        .any(|hold| hold.cause == crate::events::GateHoldCause::RevisedChangesRequested)
    {
        crate::events::GateHoldCause::RevisedChangesRequested
    } else {
        crate::events::GateHoldCause::OwnerGate
    };
    if let Err(error) = log.log(&Event::CandidateHeld {
        project: considered.project.slug.clone(),
        candidate: candidate.clone(),
        commits: Vec::new(),
        gate_holds: holds,
    }) {
        tracing::warn!(
            event = "event_not_logged",
            name = "runner.candidate_held",
            project = %considered.project.slug,
            error = %error
        );
    }
    Some(cause)
}

/// Reads the project's watched upstream and integration refs.
fn read_upstream(
    state: &RunnerState,
    log: &DbEventLog,
    considered: &Considered,
    remote_main: Option<&instrukt_core::ids::CommitSha>,
    now: Timestamp,
) {
    let project = &considered.project;
    match considered.config.events_watch() {
        Ok(watched) if !watched.is_empty() => {
            if let Err(err) = sources::upstream_changes(
                state,
                log,
                &project.slug,
                &project.root,
                &watched,
                remote_main,
                now,
            ) {
                tracing::warn!(event = "upstream_watch_failed", project = %project.slug, error = %err);
            }
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(event = "events_watch_unreadable", project = %project.slug, error = %err)
        }
    }
}

/// Computes the earliest clock timestamp for an early notice-driven round:
/// `NOTICE_COALESCE_WINDOW` after `urgent_since` and at least
/// `NOTICE_MIN_EARLY_GAP` after `last_early`. Guards against backwards clock
/// steps so an NTP adjustment never stalls pending notices.
fn early_round_due(
    urgent_since: Option<Timestamp>,
    last_early: Option<Timestamp>,
    now: Timestamp,
) -> Option<Timestamp> {
    let since = urgent_since?;
    if now < since {
        return Some(now);
    }
    let mut target = since.checked_add(NOTICE_COALESCE_WINDOW).unwrap_or(now);
    if let Some(prev) = last_early.filter(|prev| *prev <= now)
        && let Ok(gap) = prev.checked_add(NOTICE_MIN_EARLY_GAP)
        && gap > target
    {
        target = gap;
    }
    Some(target)
}

#[cfg(test)]
mod early_round_tests {
    use super::*;

    #[test]
    fn early_round_due_coalesces_spaces_and_handles_clock_step_back() {
        let base: Timestamp = "2030-01-10T12:00:00Z".parse().unwrap();
        assert_eq!(early_round_due(None, None, base), None);
        assert_eq!(
            early_round_due(Some(base), None, base),
            Some("2030-01-10T12:00:05Z".parse().unwrap())
        );
        // When an early round ran 2 seconds earlier, enforce the 15s minimum gap.
        let urgent: Timestamp = "2030-01-10T12:00:02Z".parse().unwrap();
        assert_eq!(
            early_round_due(Some(urgent), Some(base), urgent),
            Some("2030-01-10T12:00:15Z".parse().unwrap())
        );
        // A backwards clock step behind `urgent_since` fires immediately rather
        // than stalling until the clock catches up.
        let stepped_back: Timestamp = "2030-01-10T11:59:50Z".parse().unwrap();
        assert_eq!(
            early_round_due(Some(urgent), Some(base), stepped_back),
            Some(stepped_back)
        );
        // A `last_early` left ahead of `now` by a backwards clock step does not
        // hold back a newer urgent notice.
        let future_last: Timestamp = "2030-01-10T12:10:00Z".parse().unwrap();
        assert_eq!(
            early_round_due(Some(base), Some(future_last), base),
            Some("2030-01-10T12:00:05Z".parse().unwrap())
        );
    }

    #[test]
    fn early_round_consumes_and_dispatches_due_sweep_and_nightly_work_once() {
        use std::path::Path;

        use instrukt_core::config::AgentSelection;
        use instrukt_core::ids::SessionRef;
        use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
        use instrukt_runtime::{
            Capability, DeliveryRealization, DispatchError, ExecutionRootMode, ExecutionRootStatus,
            InputObservation, InputState, RuntimeAdapter, RuntimeError, RuntimeFactory,
            RuntimeRegistry, RuntimeStart, SelectionOperation, SendEvidence, Thread, TurnFile,
        };

        struct NoopRuntime;
        impl CallerIdentityLookup for NoopRuntime {
            fn lookup_caller(&self, _env: &Env) -> Option<CallerIdentity> {
                None
            }
            fn caller_variables(&self) -> &'static [&'static str] {
                &[]
            }
        }
        impl RuntimeAdapter for NoopRuntime {
            fn runtime_name(&self) -> &'static str {
                "t3"
            }
            fn provider_snapshot(
                &self,
                _home: &Home,
            ) -> Result<instrukt_runtime::ProviderSnapshot, RuntimeError> {
                Err(RuntimeError::Refused("unused".into()))
            }
            fn selection_realization(&self, _operation: SelectionOperation) -> String {
                String::new()
            }
            fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
                selection.clone()
            }
            fn launch_scope(&self, _home: &Home) -> String {
                String::new()
            }
            fn resolve_launch(
                &self,
                request: &RuntimeStart,
                _existing: Option<&SessionRef>,
            ) -> Result<RuntimeStart, RuntimeError> {
                Ok(request.clone())
            }
            fn accepted_start(&self, _request: &RuntimeStart) -> Result<bool, RuntimeError> {
                Ok(false)
            }
            fn create_thread(
                &self,
                _request: &RuntimeStart,
                _files: &[TurnFile],
            ) -> Result<SessionRef, RuntimeError> {
                Err(RuntimeError::Refused("unused".into()))
            }
            fn verify_start(
                &self,
                _request: &RuntimeStart,
                _thread: &Thread,
            ) -> Result<(), RuntimeError> {
                Ok(())
            }
            fn verify_placement(
                &self,
                _request: &RuntimeStart,
                _thread: &Thread,
            ) -> Result<(), RuntimeError> {
                Ok(())
            }
            fn verify_thread_project(
                &self,
                _checkout: &Path,
                _thread: &Thread,
                _key: Option<&str>,
            ) -> Result<(), RuntimeError> {
                Ok(())
            }
            fn execution_root(
                &self,
                _root: &Path,
                _mode: ExecutionRootMode,
            ) -> Result<ExecutionRootStatus, RuntimeError> {
                Ok(ExecutionRootStatus {
                    project_id: None,
                    created: false,
                })
            }
            fn delivery_realization(&self) -> DeliveryRealization {
                DeliveryRealization::Queued
            }
            fn supports(&self, _capability: Capability) -> bool {
                false
            }
            fn observe_send(
                &self,
                _session: &SessionRef,
                _text: &str,
                _command_id: Option<&str>,
            ) -> Result<SendEvidence, RuntimeError> {
                Ok(SendEvidence::Unresolved)
            }
            fn observe_input(
                &self,
                _session: &SessionRef,
                _text: &str,
                now: Timestamp,
            ) -> Result<InputObservation, RuntimeError> {
                Ok(InputObservation {
                    state: InputState::Unknown,
                    reference: None,
                    source: "noop".into(),
                    observed_at: now,
                })
            }
            fn list(&self, _checkout: &Path) -> Result<Vec<Thread>, RuntimeError> {
                Ok(Vec::new())
            }
            fn dispatch_send(
                &self,
                _session: &SessionRef,
                _command_id: &str,
                _text: &str,
                _files: &[TurnFile],
                _before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
            ) -> Result<(), DispatchError> {
                Ok(())
            }
            fn send(&self, _session: &SessionRef, _text: &str) -> Result<(), RuntimeError> {
                Ok(())
            }
            fn read_state(&self, _session: &SessionRef) -> Result<Thread, RuntimeError> {
                Err(RuntimeError::Refused("unused".into()))
            }
        }
        impl RuntimeFactory for NoopRuntime {
            fn runtime_name(&self) -> &'static str {
                "t3"
            }
            fn create(&self, _env: &Env) -> Arc<dyn RuntimeAdapter> {
                Arc::new(NoopRuntime)
            }
        }

        crate::history::install_test_runtime();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        // Seed prior wake-up and sweep right before both the 30-minute sweep
        // cadence and the 03:15 UTC nightly feedback curation boundary.
        let prev_wake: Timestamp = "2030-01-10T03:14:30Z".parse().unwrap();
        let prev_sweep: Timestamp = "2030-01-10T02:44:30Z".parse().unwrap();
        ticks::record_wakeup_with_events(&state, prev_wake, &[], None, None).unwrap();
        ticks::record_sweep(&state, prev_sweep).unwrap();

        let admitted = Arc::new(Admitted::load(&home).unwrap().generation);
        let env = Env::default();
        let wiring = RunnerWiring {
            runtimes: RuntimeRegistry::new().with(Arc::new(NoopRuntime)),
            ..RunnerWiring::default()
        };
        let reports = crate::review::ProposalReports::default();
        let meter = instrukt_outside::CallMeter::new();
        let tz = TimeZone::UTC;
        let cx = RunnerContext {
            home: &home,
            env: &env,
            tz: &tz,
            wiring: &wiring,
            reports: &reports,
            meter: &meter,
        };
        let early_now: Timestamp = "2030-01-10T03:15:05Z".parse().unwrap();
        let current_time = Arc::new(std::sync::Mutex::new(early_now));
        let clock_cell = Arc::clone(&current_time);
        let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> =
            Arc::new(move || *clock_cell.lock().unwrap());
        let outside_gate = instrukt_outside::Gate::new(
            Arc::clone(&clock),
            Arc::new(std::time::Instant::now),
            instrukt_outside::Report::log(),
        );
        let owed = OwedSources::default();
        let feedback_stop = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut service_start = false;
        let mut scheduled_work = ScheduledWakeWork::new();

        // Early round crosses both the sweep cadence and 03:15 nightly boundary.
        let invocation = crate::keyed::RuntimeInvocation::try_acquire(&home)
            .unwrap()
            .expect("dispatch lock free");
        let early_outcome = execute_early_round(
            EarlyRoundContext {
                cx: &cx,
                state: &state,
                clock: &clock,
                admitted: &admitted,
                considered: &[],
                outside_gate: &outside_gate,
                platform: None,
                owed: &owed,
                host_admission: crate::host_resources::HostResourceAdmission::Permit,
                feedback_stop: &feedback_stop,
                quota_watch: None,
            },
            invocation,
            &mut service_start,
            &mut scheduled_work,
        )
        .unwrap();
        assert_eq!(
            early_outcome,
            WakeOutcome {
                feedback_due: true,
                sweep: true,
            }
        );
        assert!(
            matches!(scheduled_work.feedback_curation, DeferredPass::Running(_)),
            "early round must start nightly feedback curation when it consumes the 03:15 boundary"
        );
        // Wait for the spawned curation thread to finish cleanly before the
        // following minute round.
        if let DeferredPass::Running(handle) = std::mem::replace(
            &mut scheduled_work.feedback_curation,
            DeferredPass::Idle(()),
        ) {
            handle.join().unwrap();
        }
        assert_eq!(ticks::last_sweep(&state).unwrap(), Some(early_now));
        assert_eq!(ticks::last_wakeup(&state).unwrap(), Some(early_now));

        // Subsequent minute round sees both boundaries already consumed and
        // does not double-run sweep or nightly curation.
        let minute_now: Timestamp = "2030-01-10T03:15:30Z".parse().unwrap();
        *current_time.lock().unwrap() = minute_now;
        let invocation = crate::keyed::RuntimeInvocation::try_acquire(&home)
            .unwrap()
            .expect("dispatch lock free");
        let minute_outcome = wake(
            &cx,
            &state,
            minute_now,
            clock.as_ref(),
            &admitted,
            &[],
            &outside_gate,
            None,
            WakeMode {
                drain: false,
                service_start,
                owed: &owed,
                host_admission: crate::host_resources::HostResourceAdmission::Permit,
            },
            &invocation,
        )
        .unwrap();
        drop(invocation);
        scheduled_work.apply(&cx, &admitted, &clock, &feedback_stop, None, minute_outcome);
        assert_eq!(
            minute_outcome,
            WakeOutcome {
                feedback_due: false,
                sweep: false,
            }
        );
        assert!(matches!(
            scheduled_work.feedback_curation,
            DeferredPass::Idle(())
        ));
    }
}
