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

pub(crate) use _work::work;

use anyhow::Context as _;
use instrukt_runner::{
    install::{Scheduler, WakeUp},
    installation::{self, InstallScope},
    runner::{self, LaunchOutcome, Maintenance, WorkerIdentity},
};
use std::{
    os::unix::process::CommandExt as _,
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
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

/// The working tree the caller stands in, if any: asked once for the slots one
/// wiring fills, which act on nothing in between, and kept by none of them.
fn caller_root(ctx: &Ctx) -> anyhow::Result<Option<PathBuf>> {
    Ok(instrukt_core::git::worktree_root(&ctx.cwd)?)
}

/// The optional-module implementations for core contexts in this
/// invocation. A module that is off leaves its slot empty. The flavor
/// schema is always wired: authored workflow files are validated whether or
/// not `todos` is on.
pub fn core_wiring(ctx: &Ctx) -> anyhow::Result<CoreWiring> {
    let root = caller_root(ctx)?;
    Ok(CoreWiring {
        caller_identity: caller_lookup(ctx)?,
        github_actors: Some(ctx.github.clone()),
        session_role: Some(Arc::new(RecordedRole(ctx.home.clone()))),
        todo_existence: _work::todo_existence(ctx, root.as_deref())?,
        todo_target_workspace: _work::todo_target_workspace(ctx)?,
        commit_exemption: _work::commit_exemption(ctx, root.as_deref())?,
        flavor_roles: _workflow::flavor_roles(ctx, root.as_deref())?,
        flavor_schema: Some(Arc::new(WorkflowSchema)),
        graph_generation: _blueprint::graph_generation(ctx, root.as_deref())?,
        configured_runtimes: None,
        proposal_recording: Some(Arc::new(instrukt_company::proposals::Recording::new(
            ctx.clock.shared(),
            ctx.runtimes.clone(),
        ))),
    })
}

/// The optional-module implementations `instrukt repo commit` may apply:
/// `todo_existence` and `flavor_roles` wired unconditionally so the
/// staged-docs gate follows the staged `instrukt.yaml`'s `modules.todos`
/// switch, while preserving `commit_exemption` and the remaining core slots.
pub fn commit_wiring(ctx: &Ctx) -> anyhow::Result<CoreWiring> {
    let elsewhere = _work::commit_author(ctx)?;
    let root = caller_root(ctx)?;
    Ok(CoreWiring {
        caller_identity: caller_lookup(ctx)?,
        github_actors: Some(match &elsewhere {
            Some(author) => author.clone(),
            None => ctx.github.clone(),
        }),
        session_role: Some(match elsewhere {
            Some(author) => author,
            None => Arc::new(RecordedRole(ctx.home.clone())),
        }),
        todo_existence: _work::available_todo_existence(ctx, root.as_deref())?,
        todo_target_workspace: None,
        commit_exemption: _work::commit_exemption(ctx, root.as_deref())?,
        flavor_roles: Some(_workflow::available_flavor_roles(ctx)),
        flavor_schema: Some(Arc::new(WorkflowSchema)),
        graph_generation: _blueprint::graph_generation(ctx, root.as_deref())?,
        configured_runtimes: None,
        proposal_recording: None,
    })
}

/// The optional-module implementations publication may apply: those of
/// `todos` wired whatever the caller's working tree switches, because
/// publication decides from the committed configuration it publishes.
pub fn publication_wiring(ctx: &Ctx) -> anyhow::Result<CoreWiring> {
    let root = caller_root(ctx)?;
    Ok(CoreWiring {
        caller_identity: caller_lookup(ctx)?,
        github_actors: Some(ctx.github.clone()),
        session_role: Some(Arc::new(RecordedRole(ctx.home.clone()))),
        todo_existence: _work::available_todo_existence(ctx, root.as_deref())?,
        todo_target_workspace: None,
        commit_exemption: None,
        flavor_roles: Some(_workflow::available_flavor_roles(ctx)),
        flavor_schema: Some(Arc::new(WorkflowSchema)),
        graph_generation: _blueprint::graph_generation(ctx, root.as_deref())?,
        configured_runtimes: configured_runtimes(ctx)?,
        proposal_recording: None,
    })
}

/// The work and workflow implementations the runner dispatches todos
/// through. The runner decides per project whether `modules.todos` is on;
/// an empty slot means the implementation is not available in this build.
pub fn runner_wiring(ctx: &Ctx) -> anyhow::Result<RunnerWiring> {
    let evidence = _work::evidence(ctx)?;
    let workflow = _workflow::runner_workflow(ctx, evidence)?;
    Ok(RunnerWiring {
        behavioral_extraction: instrukt_runner::interfaces::BehavioralExtractionPort::Owner(
            _work::behavioral_extraction(ctx)?,
        ),
        session_attribution: Some(_work::session_attribution(ctx)),
        runtimes: ctx.runtimes.clone(),
        github_credentials: Some(ctx.github.clone()),
        review: Some(_work::review(ctx)?),
        work: Some(_work::ports(ctx)?),
        todo_ownership: Some(_work::todo_ownership(ctx)?),
        workflow: Some(workflow.clone()),
        standings: Some(workflow),
        company: Some(company(&ctx.meter)),
        evaluation: Some(_work::evaluation(ctx)?),
        peer_commands: Some(_work::peer_commands(ctx)?),
        screening: Some(_runner::text_screening()),
        publication: publication_wiring(ctx)?,
    })
}

/// Installation and live restore must consider every owner, including
/// stores left by modules which are now disabled.
pub fn migration_sources(
    home: &instrukt_core::home::Home,
) -> Result<instrukt_runner::installation::MigrationSources, instrukt_core::config::ConfigError> {
    Ok(instrukt_runner::installation::MigrationSources {
        stores: vec![instrukt_todos::activity::store(home)],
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

/// Provider-neutral conversation ingress port for `webhooks serve`, built
/// directly from the binary's connector registry and process meter
/// (independently of `Ports.hosted`).
pub fn conversation_intake(
    ctx: &Ctx,
) -> std::sync::Arc<dyn instrukt_runner::interfaces::ConversationIntake> {
    instrukt_company::conversations::conversation_intake(
        crate::connectors::builders(),
        instrukt_core::config::Env::from_process(),
        ctx.meter.clone(),
        ctx.clock.shared(),
    )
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
pub fn work_ports(ctx: &Ctx) -> anyhow::Result<WorkPorts> {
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
pub fn work_evidence(ctx: &Ctx) -> anyhow::Result<Arc<dyn WorkEvidence>> {
    _work::evidence(ctx)
}

/// The runner's event log, for work's finalize-ready stamp.
pub fn event_log(ctx: &Ctx) -> Arc<dyn EventLog> {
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
    let release_docs = CompiledReleaseDocs {
        caller_identity: match caller_lookup(ctx) {
            Ok(identity) => identity,
            Err(error) if check => {
                tracing::debug!(event = "release_docs_inspection_without_caller", %error);
                None
            }
            Err(error) => return Err(error),
        },
        configured_runtimes: match configured_runtimes(ctx) {
            Ok(configured) => configured,
            Err(error) if check => {
                tracing::debug!(event = "release_docs_inspection_without_runtimes", %error);
                None
            }
            Err(error) => return Err(error),
        },
    };
    action(&installation::Request {
        home: &ctx.home,
        cwd: &ctx.cwd,
        env: &env,
        runtimes: &ctx.runtimes,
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
        release_docs: Some(&release_docs),
        registrations: installation::Registrations::default(),
    })
    .map_err(Into::into)
}

struct CompiledReleaseDocs {
    caller_identity: Option<Arc<dyn instrukt_core::interfaces::CallerIdentityLookup>>,
    configured_runtimes: Option<Arc<dyn instrukt_core::interfaces::ConfiguredAgentRuntimes>>,
}

impl instrukt_core::interfaces::ReleaseDocs for CompiledReleaseDocs {
    fn converge(
        &self,
        home: &instrukt_core::home::Home,
        now: jiff::Timestamp,
    ) -> Result<instrukt_core::publication::ReleaseDocsReport, instrukt_core::publication::SyncError>
    {
        let manifest = instrukt_core::publication::ReleaseDocsManifest::from_metadata(
            instrukt_platform_docs::positions(),
            instrukt_platform_docs::host_positions(),
            instrukt_core::BUILD_VERSION,
            instrukt_core::BUILD_SOURCE_COMMIT,
            instrukt_platform_docs::INVENTORY_DIGEST,
        )?;
        let wiring = CoreWiring {
            caller_identity: self.caller_identity.clone(),
            configured_runtimes: self.configured_runtimes.clone(),
            ..CoreWiring::default()
        };
        instrukt_core::publication::converge_release_docs_lazy(
            home,
            &manifest,
            || {
                instrukt_core::publication::ReleaseDocsSource::from_entries_with_digest(
                    instrukt_platform_docs::files()
                        .iter()
                        .map(|(path, bytes)| (path.as_str(), *bytes)),
                    instrukt_core::BUILD_VERSION,
                    instrukt_core::BUILD_SOURCE_COMMIT,
                    instrukt_platform_docs::INVENTORY_DIGEST,
                )
            },
            &wiring,
            now,
        )
    }

    fn inspect(
        &self,
        home: &instrukt_core::home::Home,
    ) -> Result<
        instrukt_core::publication::ReleaseDocsInspection,
        instrukt_core::publication::PublicationError,
    > {
        let manifest = instrukt_core::publication::ReleaseDocsManifest::from_metadata(
            instrukt_platform_docs::positions(),
            instrukt_platform_docs::host_positions(),
            instrukt_core::BUILD_VERSION,
            instrukt_core::BUILD_SOURCE_COMMIT,
            instrukt_platform_docs::INVENTORY_DIGEST,
        )?;
        instrukt_core::publication::inspect_release_docs(home, &manifest)
    }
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
        .current_dir(&ctx.cwd);
    spawn_detached_maintenance_process(owner, &mut command, true)
}

fn spawn_detached_maintenance_process(
    owner: &'static str,
    command: &mut Command,
    propagate_reaper_error: bool,
) -> anyhow::Result<LaunchOutcome> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn()?;
    let pid = child.id();
    let reaper = std::thread::Builder::new()
        .name(format!("{owner}-maintenance-reaper"))
        .spawn(move || match child.wait() {
            Ok(status) if status.success() => {}
            Ok(status) => tracing::warn!(event = "maintenance_process_failed", owner, %status),
            Err(error) => tracing::warn!(event = "maintenance_process_unobserved", owner, %error),
        });
    if let Err(error) = reaper {
        if propagate_reaper_error {
            return Err(error.into());
        }
        // A post-spawn reaper failure cannot justify launching a second worker.
        tracing::warn!(event = "maintenance_reaper_unstarted", owner, pid, %error);
    }
    Ok(LaunchOutcome::Started(WorkerIdentity::Process(pid)))
}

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
    let path_env = match std::env::var("PATH") {
        Ok(value) if !value.trim().is_empty() => value,
        _ => {
            return LaunchOutcome::Refused("PATH is not set in the runner environment".into());
        }
    };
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
    let managed_systemd = scheduler == Scheduler::SystemdUser
        && invocation_id.is_some_and(|value| !value.trim().is_empty());
    if managed_systemd {
        instrukt_runner::install::launch_systemd_transient(
            &instrukt_runner::install::SystemdTransientLaunch {
                home: &ctx.home,
                executable: &executable,
                work_dir,
                path_env: &path_env,
                maint_env: &maint_env,
                budget,
            },
        )
    } else {
        let mut command = Command::new(&executable);
        command
            .env_clear()
            .envs(&maint_env.set)
            .args(["tick", "--self-update"])
            .current_dir(work_dir);
        match spawn_detached_maintenance_process("self-update", &mut command, false) {
            Ok(outcome) => outcome,
            Err(error) => LaunchOutcome::Refused(format!(
                "cannot spawn self-update maintenance worker: {error}"
            )),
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

/// The company in whose conversation `session` may use the administrator's
/// access for the command at hand.
pub fn admit_administrators_access(
    ctx: &Ctx,
    session: Option<&instrukt_core::ids::SessionRef>,
) -> anyhow::Result<instrukt_core::ids::ProjectSlug> {
    let session = session.context(
        "the administrator's access is asked for inside a company conversation; outside one it is there without asking",
    )?;
    let env = environment(ctx)?;
    let runtime = instrukt_core::config::Configuration::load_global(&ctx.home)?.runner_runtime()?;
    let adapter = crate::runtimes::adapter(runtime.name(), &env)?;
    Ok(
        instrukt_company::conversations::admit_administrators_access(
            &ctx.home,
            adapter.as_ref(),
            session,
        )?,
    )
}

/// The member with `email`, reached through the session's own company
/// conversation or the named company and connector.
pub fn sign_in_recipient(
    ctx: &Ctx,
    session: Option<&instrukt_core::ids::SessionRef>,
    company: Option<&instrukt_core::ids::ProjectSlug>,
    connector: Option<&str>,
    email: &str,
) -> anyhow::Result<Speaker> {
    let env = environment(ctx)?;
    let builders = crate::connectors::builders();
    let env_lookup = |key: &str| env.get(key).map(str::to_owned);
    Ok(instrukt_company::conversations::sign_in_recipient(
        &instrukt_company::conversations::OutreachContext {
            home: &ctx.home,
            caller: session,
            target: instrukt_company::conversations::OutreachTarget { company, connector },
            builders: &builders,
            env_lookup: &env_lookup,
            meter: &ctx.meter,
            now: ctx.clock.now(),
        },
        email,
    )?)
}

/// Delivers a private MCP sign-in link or outcome direct message directly
/// through the company's declared connector outside any SQLite lock.
pub fn send_sign_in_dm(
    ctx: &Ctx,
    message: instrukt_runner::mcp::SignInDirectMessage<'_>,
) -> Result<(), String> {
    let env = environment(ctx).map_err(|error| error.to_string())?;
    let builders = crate::connectors::builders();
    let env_lookup = |key: &str| env.get(key).map(str::to_owned);
    instrukt_company::conversations::send_sign_in_direct_message(
        instrukt_company::conversations::SignInDirectMessageRequest {
            home: &ctx.home,
            company: message.company,
            connector: message.connector,
            conversation: message.conversation,
            recipient: message.recipient,
            text: message.text,
            builders: &builders,
            env_lookup: &env_lookup,
            meter: &ctx.meter,
            gate: None,
            now: ctx.clock.now(),
        },
    )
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
