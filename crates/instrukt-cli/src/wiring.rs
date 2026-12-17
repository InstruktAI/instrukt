//! Wiring of optional modules into the interfaces core and the runner
//! declare. Only the wiring files decide which module implementation
//! answers; each module's file wires it only when its switch is on.
//!
//! This file composes; it is settled for wave 3. Each builder fills only
//! their own file under `wiring/`:
//!
//! | File | Builder | Supplies |
//! | --- | --- | --- |
//! | `wiring/_work.rs` | work | core's `TodoExistence`; the runner's [`WorkPorts`]; [`WorkEvidence`] for workflow |
//! | `wiring/_workflow.rs` | workflow | core's `FlavorRoles`; the runner's `WorkflowAssignments` |
//! | `wiring/_blueprint.rs` | blueprint | core's `GraphGeneration` |
//! | `wiring/_runner.rs` | runner | the [`EventLog`] work's finalize-ready stamp appends to |

mod _blueprint;
mod _runner;
mod _work;
mod _workflow;

use anyhow::Context as _;
use instrukt_runner::{
    install::{MaintenanceEnvironment, Scheduler, WakeUp},
    installation::{self, InstallScope},
    runner::{self, LaunchOutcome, Maintenance, WorkerIdentity},
};
use std::{
    io::Read as _,
    os::unix::process::CommandExt as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use instrukt_core::interfaces::CoreWiring;
use instrukt_runner::events::EventLog;
use instrukt_runner::interfaces::{RunnerWiring, WorkPorts};
use instrukt_todos::evidence::WorkEvidence;
use instrukt_todos::workflow::WorkflowSchema;

use crate::context::Ctx;
use instrukt_runner::mcp::{McpError, Speaker};

/// Caller context is resolved once at the composition root. No runtime is
/// inferred from native variables, and no runtime command is executed here.
pub fn caller_lookup(
    ctx: &Ctx,
) -> anyhow::Result<Option<Arc<dyn instrukt_core::interfaces::CallerIdentityLookup>>> {
    // Read as caller resolution reads it (`authorization::caller_identity`).
    let inspection = ctx.home.opened(instrukt_core::home::Opening::Diagnostic);
    let process_env = instrukt_core::config::Env::from_process();
    let config = instrukt_core::config::Configuration::load_global(&inspection)?;
    match config.runner_runtime() {
        Ok(runtime) => {
            let adapter = crate::runtimes::adapter(runtime.name(), &process_env)?;
            let caller: Arc<dyn instrukt_core::interfaces::CallerIdentityLookup> = adapter;
            Ok(Some(caller))
        }
        Err(error) => {
            tracing::debug!(event="caller_lookup_unavailable",error=%error);
            Ok(None)
        }
    }
}
/// The selected runtime's adapter, asked which agent runtimes are configured,
/// as [`caller_lookup`] selects it: an unset `runner.runtime` selects the
/// compiled adapter. `None` only when the machine layer names no compiled
/// adapter.
pub fn configured_runtimes(
    ctx: &Ctx,
) -> anyhow::Result<Option<Arc<dyn instrukt_core::interfaces::ConfiguredAgentRuntimes>>> {
    let config = instrukt_core::config::Configuration::load_global(&ctx.home)?;
    match config.runner_runtime() {
        Ok(runtime) => Ok(Some(Arc::new(ConfiguredRuntimes(
            crate::runtimes::adapter(runtime.name(), &instrukt_core::config::Env::from_process())?,
        )))),
        Err(error) => {
            tracing::debug!(event = "configured_runtimes_unavailable", error = %error);
            Ok(None)
        }
    }
}

/// The selected runtime's adapter, answering publication's question.
struct ConfiguredRuntimes(Arc<dyn instrukt_runner::runtime::RuntimeAdapter>);

impl instrukt_core::interfaces::ConfiguredAgentRuntimes for ConfiguredRuntimes {
    fn configured(
        &self,
        home: &instrukt_core::home::Home,
        env: &instrukt_core::config::Env,
    ) -> instrukt_core::interfaces::Answer {
        match self.0.configured_agent_runtimes(home, env) {
            Ok(instances) => instrukt_core::interfaces::Answer::Reported(instances),
            Err(error) => instrukt_core::interfaces::Answer::Unreachable {
                runtime: self.0.runtime_name().to_owned(),
                cause: error.to_string(),
            },
        }
    }
}

pub fn environment(ctx: &Ctx) -> anyhow::Result<instrukt_core::config::Env> {
    let env = instrukt_core::config::Env::from_process();
    Ok(match caller_lookup(ctx)? {
        Some(lookup) => env.with_caller(lookup.as_ref()),
        None => env,
    })
}

/// The optional-module implementations for core contexts in this
/// invocation. A module that is off leaves its slot empty. The flavor
/// schema is always wired: authored workflow files are validated whether or
/// not `todos` is on.
pub fn core_wiring(ctx: &Ctx) -> anyhow::Result<CoreWiring> {
    Ok(CoreWiring {
        caller_identity: caller_lookup(ctx)?,
        github_actors: Some(ctx.github.clone()),
        session_role: Some(Arc::new(RecordedRole(ctx.home.clone()))),
        todo_existence: _work::todo_existence(ctx)?,
        commit_exemption: _work::commit_exemption(ctx)?,
        flavor_roles: _workflow::flavor_roles(ctx)?,
        flavor_schema: Some(Arc::new(WorkflowSchema)),
        graph_generation: _blueprint::graph_generation(ctx)?,
        configured_runtimes: None,
        proposal_recording: Some(Arc::new(instrukt_company::proposals::Recording::new(
            ctx.clock.shared(),
            crate::runtimes::registry(),
        ))),
    })
}

/// The optional-module implementations `instrukt repo commit` may apply:
/// `todo_existence` and `flavor_roles` wired unconditionally so the
/// staged-docs gate follows the staged `instrukt.yaml`'s `modules.todos`
/// switch, while preserving `commit_exemption` and the remaining core slots.
pub fn commit_wiring(ctx: &Ctx) -> anyhow::Result<CoreWiring> {
    Ok(CoreWiring {
        caller_identity: caller_lookup(ctx)?,
        github_actors: Some(ctx.github.clone()),
        session_role: Some(Arc::new(RecordedRole(ctx.home.clone()))),
        todo_existence: _work::available_todo_existence(ctx)?,
        commit_exemption: _work::commit_exemption(ctx)?,
        flavor_roles: Some(_workflow::available_flavor_roles(ctx)),
        flavor_schema: Some(Arc::new(WorkflowSchema)),
        graph_generation: _blueprint::graph_generation(ctx)?,
        configured_runtimes: None,
        proposal_recording: None,
    })
}

/// The optional-module implementations publication may apply: those of
/// `todos` wired whatever the caller's working tree switches, because
/// publication decides from the committed configuration it publishes.
pub fn publication_wiring(ctx: &Ctx) -> anyhow::Result<CoreWiring> {
    Ok(CoreWiring {
        caller_identity: caller_lookup(ctx)?,
        github_actors: Some(ctx.github.clone()),
        session_role: Some(Arc::new(RecordedRole(ctx.home.clone()))),
        todo_existence: _work::available_todo_existence(ctx)?,
        commit_exemption: None,
        flavor_roles: Some(_workflow::available_flavor_roles(ctx)),
        flavor_schema: Some(Arc::new(WorkflowSchema)),
        graph_generation: _blueprint::graph_generation(ctx)?,
        configured_runtimes: configured_runtimes(ctx)?,
        proposal_recording: None,
    })
}

/// The work and workflow implementations the runner dispatches todos
/// through. The runner decides per project whether `modules.todos` is on;
/// an empty slot means the implementation is not available in this build.
pub fn runner_wiring(ctx: &Ctx) -> anyhow::Result<RunnerWiring> {
    let evidence = _work::evidence(ctx)?;
    Ok(RunnerWiring {
        behavioral_extraction: instrukt_runner::interfaces::BehavioralExtractionPort::Owner(
            _work::behavioral_extraction(ctx)?,
        ),
        session_attribution: Some(_work::session_attribution(ctx)),
        runtimes: crate::runtimes::registry(),
        github_credentials: Some(ctx.github.clone()),
        review: Some(_work::review(ctx)?),
        work: _work::ports(ctx)?,
        todo_ownership: Some(_work::todo_ownership(ctx)?),
        workflow: _workflow::assignments(ctx, evidence.clone())?,
        standings: _workflow::standings(ctx, evidence)?,
        company: Some(company(&ctx.meter)),
        evaluation: Some(_work::evaluation(ctx)?),
    })
}

/// Installation and live restore must consider every owner, including
/// stores left by modules which are now disabled.
pub fn migration_sources(
    home: &instrukt_core::home::Home,
) -> Result<instrukt_runner::installation::MigrationSources, instrukt_core::config::ConfigError> {
    Ok(instrukt_runner::installation::MigrationSources {
        stores: vec![instrukt_todos::activity::store(home)],
        review: Some(instrukt_todos::work::review::review_migration),
        company: Some(instrukt_company::conversations::company_migration),
    })
}

/// The company the runner hosts, built with the binary's connector
/// registry and host-made outside-call meter.
pub fn company(
    meter: &instrukt_outside::CallMeter,
) -> std::sync::Arc<dyn instrukt_runner::interfaces::CompanyPorts> {
    std::sync::Arc::new(instrukt_company::conversations::Ports::new(
        crate::connectors::builders(),
        meter.clone(),
    ))
}

/// Work's lock-free todo workspace/branch ownership lookup, wired
/// unconditionally for ad-hoc submission and reclamation.
pub fn todo_ownership(
    ctx: &Ctx,
) -> anyhow::Result<Arc<dyn instrukt_runner::interfaces::TodoWorkspaceOwnership>> {
    _work::todo_ownership(ctx)
}

/// Work's command contract, for `instrukt todo work`'s deliberate
/// pickup claim (workflow) and for work's own commands.
pub fn work_ports(ctx: &Ctx) -> anyhow::Result<Option<WorkPorts>> {
    _work::ports(ctx)
}

/// Work's record handle for commands that query session bindings directly.
pub fn work_instance(ctx: &Ctx) -> anyhow::Result<instrukt_todos::work::Work> {
    _work::work(ctx)
}

/// What fleet attention reads of the work record, for `instrukt events
/// raise`.
pub fn fleet_record(
    ctx: &Ctx,
) -> anyhow::Result<Arc<dyn instrukt_runner::interfaces::FleetRecord>> {
    Ok(Arc::new(_work::work(ctx)?))
}

/// Work's evidence read contract, for workflow's fact provider.
pub fn work_evidence(ctx: &Ctx) -> anyhow::Result<Option<Arc<dyn WorkEvidence>>> {
    _work::evidence(ctx)
}

/// The runner's event log, for work's finalize-ready stamp.
pub fn event_log(ctx: &Ctx) -> anyhow::Result<Option<Arc<dyn EventLog>>> {
    _runner::event_log(ctx)
}

pub(crate) struct RecordedRole(pub(crate) instrukt_core::home::Home);
impl instrukt_core::interfaces::SessionRoleLookup for RecordedRole {
    fn role(
        &self,
        session: &instrukt_core::ids::SessionRef,
    ) -> Result<Option<instrukt_core::ids::RoleName>, instrukt_core::interfaces::InterfaceError>
    {
        instrukt_runner::assignments::resolve(
            &self.0,
            session,
            instrukt_todos::work::recorded_assignment,
            instrukt_company::conversations::conversation_assignment,
        )
        .map(|a| a.map(|a| a.role))
        .map_err(|e| instrukt_core::interfaces::InterfaceError {
            module: "assignments",
            message: e.to_string(),
        })
    }
}

pub fn execute_runner(ctx: &Ctx, command: runner::Command) -> anyhow::Result<runner::TickOutcome> {
    let clock = ctx.clock.clone();
    runner::Invocation {
        home: &ctx.home,
        cwd: &ctx.cwd,
        company: company(&ctx.meter).as_ref(),
        meter: &ctx.meter,
    }
    .execute(
        command,
        move || clock.now(),
        || Ok((environment(ctx)?, runner_wiring(ctx)?)),
        |owner| start_maintenance(ctx, owner),
    )
}

pub fn install(
    ctx: &mut Ctx,
    scope: InstallScope,
    check: bool,
    defer_restart: bool,
) -> anyhow::Result<installation::Report> {
    installation::install(
        ctx,
        check,
        defer_restart,
        |ctx| with_installation(ctx, false, scope, installation::upgrade),
        Ctx::turn_writing,
        |ctx, apply| with_installation(ctx, check, scope, apply),
    )
}

pub fn with_installation<T, E>(
    ctx: &Ctx,
    check: bool,
    scope: InstallScope,
    action: impl FnOnce(&installation::Request<'_>) -> Result<T, E>,
) -> anyhow::Result<T>
where
    E: Into<anyhow::Error>,
{
    let path_env = std::env::var("PATH").unwrap_or_default();
    let executable = executable()?;
    let company = company(&ctx.meter);
    // An inspection reports what it can read: a machine layer that cannot
    // be read leaves it without the caller's identity, and the inspection
    // names what it could not read.
    let env = match environment(ctx) {
        Ok(env) => env,
        Err(error) if check => {
            tracing::debug!(event = "inspection_without_caller", %error);
            instrukt_core::config::Env::from_process()
        }
        Err(error) => return Err(error),
    };
    let runtimes = crate::runtimes::registry();
    action(&installation::Request {
        home: &ctx.home,
        cwd: &ctx.cwd,
        env: &env,
        runtimes: &runtimes,
        scheduler: Scheduler::detect(Some(&path_env)),
        wake: WakeUp {
            home: &ctx.home,
            locations: instrukt_runner::install::SchedulerLocations::resolve(&ctx.home, &env)?,
            executable: &executable,
            path_env: &path_env,
        },
        check,
        scope,
        github: ctx.github.as_ref(),
        now: ctx.clock.now(),
        company: Some(company.as_ref()),
        migrations: migration_sources(&ctx.home)?,
        migrated: false,
        defer_runner_restart: false,
        meter: &ctx.meter,
    })
    .map_err(Into::into)
}

/// This `instrukt` binary.
fn executable() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("cannot locate the instrukt binary")?;
    std::fs::canonicalize(&exe)
        .with_context(|| format!("cannot resolve the instrukt binary {}", exe.display()))
}

/// Finite owner work follows the established hook-worker process pattern;
/// the foreground caller and unrelated commands wait on no maintenance lock.
fn start_maintenance(ctx: &Ctx, maintenance: Maintenance) -> anyhow::Result<LaunchOutcome> {
    if let Maintenance::SelfUpdate { budget } = maintenance {
        return Ok(start_self_update_maintenance(ctx, budget));
    }
    let (arguments, owner) = match maintenance {
        Maintenance::History => (["history", "maintain"], "history"),
        Maintenance::Activity => (["tick", "--activity-capture"], "activity-capture"),
        Maintenance::Retention => (["tick", "--retention-maintenance"], "thread-retention"),
        Maintenance::SelfUpdate { .. } => unreachable!(),
    };
    let executable = std::env::current_exe()?;
    let mut command = Command::new(&executable);
    instrukt_core::git::strip_repository_env(&mut command)
        .args(arguments)
        .env("INSTRUKT_HOME", ctx.home.root())
        .current_dir(&ctx.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn()?;
    let pid = child.id();
    if let Err(error) = std::thread::Builder::new()
        .name(format!("{owner}-maintenance-reaper"))
        .spawn(move || match child.wait() {
            Ok(status) if status.success() => {}
            Ok(status) => tracing::warn!(event="maintenance_process_failed",owner,%status),
            Err(error) => tracing::warn!(event="maintenance_process_unobserved",owner,%error),
        })
    {
        tracing::warn!(event = "maintenance_reaper_unstarted", owner, pid, %error);
    }
    Ok(LaunchOutcome::Started(WorkerIdentity::Process(pid)))
}

static TRANSIENT_NONCE: AtomicU64 = AtomicU64::new(1);

fn start_self_update_maintenance(ctx: &Ctx, budget: Duration) -> LaunchOutcome {
    if budget.is_zero() {
        return LaunchOutcome::Refused("no startup budget remaining in minute wake".into());
    }
    let executable = match executable() {
        Ok(exe) => exe,
        Err(error) => {
            return LaunchOutcome::Refused(format!("cannot locate instrukt executable: {error}"));
        }
    };
    let path_env = std::env::var("PATH").unwrap_or_default();
    let process_env = instrukt_core::config::Env::from_process();
    let maint_env = match instrukt_runner::install::maintenance_environment(
        &ctx.home,
        &process_env,
        &executable,
        &path_env,
    ) {
        Ok(env) => env,
        Err(error) => {
            return LaunchOutcome::Refused(format!(
                "cannot prepare maintenance environment: {error}"
            ));
        }
    };
    let scheduler = Scheduler::detect(Some(&path_env));
    let invocation_id = process_env.get("INVOCATION_ID");
    let work_dir = if ctx.home.root().is_dir() {
        ctx.home.root()
    } else {
        ctx.cwd.as_path()
    };
    launch_self_update_worker(&SelfUpdateLaunch {
        home: &ctx.home,
        executable: &executable,
        work_dir,
        path_env: &path_env,
        maint_env: &maint_env,
        scheduler,
        invocation_id,
        budget,
    })
}

struct SelfUpdateLaunch<'a> {
    home: &'a instrukt_core::home::Home,
    executable: &'a Path,
    work_dir: &'a Path,
    path_env: &'a str,
    maint_env: &'a MaintenanceEnvironment,
    scheduler: Scheduler,
    invocation_id: Option<&'a str>,
    budget: Duration,
}

fn launch_self_update_worker(launch: &SelfUpdateLaunch<'_>) -> LaunchOutcome {
    let managed_systemd = launch.scheduler == Scheduler::SystemdUser
        && launch
            .invocation_id
            .is_some_and(|value| !value.trim().is_empty());
    if managed_systemd {
        launch_systemd_transient(launch)
    } else {
        launch_process_group_worker(launch.executable, launch.work_dir, launch.maint_env)
    }
}

fn launch_process_group_worker(
    executable: &Path,
    work_dir: &Path,
    maint_env: &MaintenanceEnvironment,
) -> LaunchOutcome {
    let mut command = Command::new(executable);
    command
        .env_clear()
        .envs(&maint_env.set)
        .args(["tick", "--self-update"])
        .current_dir(work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return LaunchOutcome::Refused(format!(
                "cannot spawn self-update maintenance worker: {error}"
            ));
        }
    };
    let pid = child.id();
    // A post-spawn reaper failure cannot justify a second launch.
    if let Err(error) = std::thread::Builder::new()
        .name("self-update-maintenance-reaper".into())
        .spawn(move || match child.wait() {
            Ok(status) if status.success() => {}
            Ok(status) => {
                tracing::warn!(event = "maintenance_process_failed", owner = "self-update", %status);
            }
            Err(error) => {
                tracing::warn!(event = "maintenance_process_unobserved", owner = "self-update", %error);
            }
        })
    {
        tracing::warn!(
            event = "maintenance_reaper_unstarted",
            owner = "self-update",
            pid,
            %error
        );
    }
    LaunchOutcome::Started(WorkerIdentity::Process(pid))
}

fn launch_systemd_transient(launch: &SelfUpdateLaunch<'_>) -> LaunchOutcome {
    let Some(systemd_run) = std::env::split_paths(launch.path_env)
        .map(|dir| dir.join("systemd-run"))
        .find(|candidate| candidate.is_file())
    else {
        return LaunchOutcome::Refused("systemd-run is not available on PATH".into());
    };
    let nonce = TRANSIENT_NONCE.fetch_add(1, Ordering::Relaxed);
    let unit = instrukt_runner::install::transient_self_update_unit(launch.home, nonce);
    let mut command = Command::new(&systemd_run);
    command
        .arg("--user")
        .arg(format!("--unit={unit}"))
        .arg("--service-type=exec")
        .arg("--collect")
        .arg(format!("--working-directory={}", launch.work_dir.display()))
        .arg("--property=StandardInput=null")
        .arg("--property=StandardOutput=null")
        .arg("--property=StandardError=null");
    for key in &launch.maint_env.unset {
        command.arg(format!("--property=UnsetEnvironment={key}"));
    }
    for (key, value) in &launch.maint_env.set {
        command.arg(format!("--setenv={key}={value}"));
    }
    command
        .arg("--")
        .arg(launch.executable)
        .arg("tick")
        .arg("--self-update")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0);

    let (mut child, group) = match instrukt_core::process::spawn(&mut command) {
        Ok(pair) => pair,
        Err(error) => {
            return LaunchOutcome::Refused(format!(
                "cannot spawn systemd-run for self-update worker: {error}"
            ));
        }
    };
    let mut stderr_pipe = child.stderr.take();
    let limit = instrukt_core::process::Limit::start(launch.budget);
    let mut pause = Duration::from_millis(5);
    loop {
        match group.try_wait(&mut child) {
            Ok(Some(status)) => {
                let _ = group.stop();
                if status.success() {
                    return LaunchOutcome::Started(WorkerIdentity::TransientUnit(unit));
                }
                let mut err_buf = Vec::new();
                if let Some(ref mut pipe) = stderr_pipe {
                    let _ = pipe.take(1024).read_to_end(&mut err_buf);
                }
                let detail = String::from_utf8_lossy(&err_buf).trim().to_owned();
                let reason = if detail.is_empty() {
                    format!("systemd-run exited with {status}")
                } else {
                    format!("systemd-run failed ({status}): {detail}")
                };
                return LaunchOutcome::Refused(reason);
            }
            Ok(None) => {
                let remaining = limit.remaining();
                if remaining.is_zero() {
                    let _ = group.stop();
                    let _ = group.wait(&mut child);
                    return LaunchOutcome::Uncertain(
                        "systemd-run timed out waiting for exec acknowledgement".into(),
                    );
                }
                std::thread::sleep(pause.min(remaining));
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            Err(error) => {
                let _ = group.stop();
                let _ = group.wait(&mut child);
                return LaunchOutcome::Uncertain(format!(
                    "could not observe systemd-run submission outcome: {error}"
                ));
            }
        }
    }
}

pub fn active_speaker(
    ctx: &Ctx,
    session: &instrukt_core::ids::SessionRef,
) -> Result<Option<Speaker>, McpError> {
    let env = environment(ctx).map_err(|error| McpError::Operation(error.to_string()))?;
    let runtime = instrukt_core::config::Configuration::load_global(&ctx.home)?.runner_runtime()?;
    let adapter = crate::runtimes::adapter(runtime.name(), &env)
        .map_err(|error| McpError::Operation(error.to_string()))?;
    instrukt_company::conversations::speaker(&ctx.home, session, adapter.as_ref())
        .map_err(map_speaker_error)
}

fn map_speaker_error(error: instrukt_company::conversations::SpeakerError) -> McpError {
    match error {
        instrukt_company::conversations::SpeakerError::Unbound { company } => {
            McpError::Unbound { company }
        }
        other => McpError::Turn {
            cause: other.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn systemd_transient_adapter_records_allowlist_unsets_and_classifies_refusal_vs_uncertain() {
        let dir = tempfile::tempdir().unwrap();
        let home = instrukt_core::home::Home::at_user_home(dir.path().to_path_buf());
        let fake_bin = dir.path().join("bin");
        std::fs::create_dir_all(&fake_bin).unwrap();
        let record_log = dir.path().join("systemd-run.args");
        let exe = dir.path().join("instrukt");

        // 1. Recording systemd-run succeeds -> Started(TransientUnit(..)) with exact args & UnsetEnvironment.
        let stub = fake_bin.join("systemd-run");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{}'; done\nexit 0\n",
                record_log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

        let env = instrukt_core::config::Env::from_pairs([(
            "INSTRUKT_WRITE_FENCE",
            "/tmp/fence:record=/tmp/f",
        )]);
        let path_str = fake_bin.to_string_lossy().into_owned();
        let maint_env =
            instrukt_runner::install::maintenance_environment(&home, &env, &exe, &path_str)
                .unwrap();
        let outcome = launch_systemd_transient(&SelfUpdateLaunch {
            home: &home,
            executable: &exe,
            work_dir: dir.path(),
            path_env: &path_str,
            maint_env: &maint_env,
            scheduler: Scheduler::SystemdUser,
            invocation_id: Some("inv-1"),
            budget: Duration::from_secs(5),
        });
        assert!(matches!(
            outcome,
            LaunchOutcome::Started(WorkerIdentity::TransientUnit(_))
        ));
        let args: Vec<String> = std::fs::read_to_string(&record_log)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        assert!(args.iter().any(|a| a == "--user"));
        assert!(args.iter().any(|a| a == "--service-type=exec"));
        assert!(args.iter().any(|a| a == "--collect"));
        assert!(
            args.iter()
                .any(|a| a == "--property=UnsetEnvironment=INSTRUKT_INSTALL_DIR"),
            "absent INSTRUKT_INSTALL_DIR must be explicitly unset on systemd manager launch: {args:?}"
        );
        assert!(
            args.iter()
                .any(|a| a == "--setenv=INSTRUKT_WRITE_FENCE=/tmp/fence:record=/tmp/f")
        );
        assert_eq!(args.last().map(String::as_str), Some("--self-update"));

        // 2. Non-zero exit -> definite Refused.
        std::fs::write(&stub, "#!/bin/sh\necho 'unit refused' >&2\nexit 1\n").unwrap();
        let refused = launch_systemd_transient(&SelfUpdateLaunch {
            home: &home,
            executable: &exe,
            work_dir: dir.path(),
            path_env: &path_str,
            maint_env: &maint_env,
            scheduler: Scheduler::SystemdUser,
            invocation_id: Some("inv-2"),
            budget: Duration::from_secs(5),
        });
        assert!(matches!(refused, LaunchOutcome::Refused(_)));

        // 3. Hanging submission past startup budget -> Uncertain (never Refused).
        std::fs::write(&stub, "#!/bin/sh\nsleep 10\n").unwrap();
        let uncertain = launch_systemd_transient(&SelfUpdateLaunch {
            home: &home,
            executable: &exe,
            work_dir: dir.path(),
            path_env: &path_str,
            maint_env: &maint_env,
            scheduler: Scheduler::SystemdUser,
            invocation_id: Some("inv-3"),
            budget: Duration::from_millis(120),
        });
        assert!(matches!(uncertain, LaunchOutcome::Uncertain(_)));
    }
}
