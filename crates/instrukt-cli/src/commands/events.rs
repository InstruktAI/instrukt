//! Read producer-generated declarations without enabling events or transport.

use std::process::ExitCode;

use instrukt_runner::events::EventCatalog;

use crate::context::Ctx;

#[derive(Debug, clap::Args)]
pub struct EventsArgs {
    #[command(subcommand)]
    command: EventsCommand,
}

#[derive(Debug, clap::Subcommand)]
enum EventsCommand {
    /// Inspect module infrastructure, scoped transport, retained readers and failures.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Inspect retained dead-letter identities, original coordinates and failure facts.
    DeadLetters {
        #[arg(long)]
        json: bool,
    },
    /// Reserve or bind a deliberate native standing assignment without runtime I/O.
    Bind(Box<BindArgs>),
    /// List declared event types and how to inspect their schema. No event
    /// infrastructure or enabled module is required.
    List {
        /// Select the first segment of a type name (instrukt, runner, workflow).
        #[arg(long)]
        domain: Option<String>,
    },
    /// Show a producer's complete declaration as JSON, including origins,
    /// data kinds, related references and any lifecycle state.
    Schema {
        /// The exact declared event type, as shown by `instrukt events list`.
        r#type: String,
    },
    /// Raise a condition about active todos of the project this session
    /// works in, for whoever answers the project's fleet attention: work
    /// that converges or conflicts, an existing solution found mid-flight,
    /// a decision a person owns, or a question its orchestrator cannot
    /// answer. Prints the raise's identity.
    Raise {
        /// The todos the condition concerns; the first is its subject.
        #[arg(required = true)]
        todos: Vec<instrukt_core::ids::TodoSlug>,
        /// The obligation at stake, in your own words.
        #[arg(long)]
        obligation: String,
    },
    /// Alert the operator from a bound standing session when human attention
    /// or action is needed. Deduplicates by `(session, episode)`.
    Alert {
        /// Stable deduplication key for this attention episode (1-128 printable non-whitespace ASCII characters).
        #[arg(long)]
        episode: String,
        /// Concise one-line summary for the operator (1-240 characters, no control characters).
        #[arg(long)]
        summary: String,
    },
}

const MAX_EPISODE_CHARS: usize = 128;

fn validate_episode(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("--episode must not be empty");
    }
    if trimmed.len() > MAX_EPISODE_CHARS {
        return Err("--episode must be at most 128 characters");
    }
    if !trimmed.chars().all(|ch| ch.is_ascii_graphic()) {
        return Err("--episode must contain only printable non-whitespace ASCII characters");
    }
    Ok(trimmed.to_owned())
}

fn validate_summary(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("--summary must not be empty");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("--summary must be a single line without control characters");
    }
    if trimmed.chars().count() > instrukt_runner::anomaly::MAX_SUMMARY_CHARS {
        return Err("--summary must be at most 240 characters");
    }
    Ok(trimmed.to_owned())
}

struct StandingAlertCaller {
    session: instrukt_core::ids::SessionRef,
    role: instrukt_core::ids::RoleName,
    procedure: String,
    home: instrukt_runner::standing::BindingHome,
}

fn standing_alert_caller(
    session: Option<instrukt_core::ids::SessionRef>,
    assignment: Option<&instrukt_core::capabilities::Assignment>,
) -> Result<StandingAlertCaller, &'static str> {
    let Some(session) = session else {
        return Err(
            "only a bound standing session may run `instrukt events alert`; this caller has no active runtime session",
        );
    };
    let Some(assignment) = assignment else {
        return Err(
            "only a bound standing session may run `instrukt events alert`; this session has no recorded standing assignment",
        );
    };
    if assignment.todo.is_some() {
        return Err(
            "todo sessions cannot run `instrukt events alert`; escalate through `instrukt events raise` or return to your dispatcher",
        );
    }
    let Some(procedure) = &assignment.procedure else {
        return Err(
            "only a bound standing session may run `instrukt events alert`; company conversations reply through `instrukt company reply` instead of alerting the operator directly",
        );
    };
    let home = if assignment.platform {
        instrukt_runner::standing::BindingHome::Platform
    } else if let Some(project) = &assignment.project {
        instrukt_runner::standing::BindingHome::Project(project.clone())
    } else if let Some(company) = &assignment.company {
        instrukt_runner::standing::BindingHome::Company(company.clone())
    } else {
        return Err(
            "this standing session's assignment records no execution home; recover its standing key before alerting the operator",
        );
    };
    Ok(StandingAlertCaller {
        session,
        role: assignment.role.clone(),
        procedure: procedure.to_string(),
        home,
    })
}

/// The project a raise belongs to: a recorded assignment's project, never
/// the directory's, or for a caller with no assignment the project it
/// stands in. A caller neither places in a project is refused with its
/// door.
fn raise_project(
    assignment: Option<&instrukt_core::capabilities::Assignment>,
    standing_in: Option<instrukt_core::ids::ProjectSlug>,
) -> Result<instrukt_core::ids::ProjectSlug, &'static str> {
    match assignment {
        Some(assignment) => assignment.project.clone().ok_or(
            "a raise comes from a session working in the project it concerns; this session's assignment is not in a project. Return the condition to the session that dispatched you, or raise it from a session working in that project",
        ),
        None => standing_in.ok_or(
            "a raise comes from a session working in the project it concerns; this directory is in no project. Run the raise from that project's checkout",
        ),
    }
}

#[derive(Debug, clap::Args)]
struct BindArgs {
    procedure: instrukt_core::ids::SnippetId,
    /// Enter a company-home procedure in this company's home.
    #[arg(long)]
    company: Option<instrukt_core::ids::ProjectSlug>,
    #[arg(long)]
    reserve: bool,
    #[arg(long)]
    reservation: Option<String>,
    #[arg(long)]
    session: Option<instrukt_core::ids::SessionRef>,
    #[arg(long)]
    evidence: Option<String>,
    #[arg(long)]
    not_started: bool,
    /// Confirm a previously observed same-key thread has stopped and been deleted.
    #[arg(long, requires = "not_started")]
    stopped: Option<instrukt_core::ids::SessionRef>,
    #[arg(long)]
    reason: Option<String>,
    #[arg(long)]
    args: Option<String>,
    #[arg(long)]
    brief: Option<String>,
    #[arg(long)]
    json: bool,
}
fn input(source: &str) -> anyhow::Result<String> {
    use std::io::Read as _;
    if source == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        Ok(text)
    } else {
        Ok(std::fs::read_to_string(source)?)
    }
}
pub fn run(args: EventsArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let catalog = EventCatalog::builtin()?;
    match args.command {
        EventsCommand::Status { json } => {
            let status = super::runner::with_installation(
                ctx,
                true,
                instrukt_runner::installation::InstallScope::All,
                instrukt_runner::installation::events_status,
            )?;
            if json {
                ctx.out.json(&status)?;
            } else {
                ctx.out.line(&serde_json::to_string_pretty(&status)?)?;
            }
        }

        EventsCommand::DeadLetters { json } => {
            let records = super::runner::with_installation(
                ctx,
                true,
                instrukt_runner::installation::InstallScope::All,
                instrukt_runner::installation::dead_letters,
            )?;
            if json {
                ctx.out.json(&records)?;
            } else {
                ctx.out.line(&serde_json::to_string_pretty(&records)?)?;
            }
        }
        EventsCommand::Bind(args) => {
            // A company home combines with no project layer: its standing
            // entry reads the machine's configuration.
            let config = if args.company.is_some() {
                instrukt_core::config::Configuration::load_global(&ctx.home)?
            } else {
                instrukt_core::config::Configuration::load_at(&ctx.home, &ctx.cwd)?
            };
            let env = crate::wiring::environment(ctx)?;
            let runtimes = crate::runtimes::registry();
            let invocation = instrukt_runner::keyed::RuntimeInvocation::acquire(
                &ctx.home,
                std::time::Duration::from_secs(120),
            )?;
            if args.reserve {
                if args.reservation.is_some()
                    || args.session.is_some()
                    || args.evidence.is_some()
                    || args.not_started
                {
                    anyhow::bail!("--reserve takes no binding or resolution fields");
                }
                let entry = instrukt_runner::launch::procedure(&ctx.home, &args.procedure)?;
                let brief = args.brief.as_deref().map(input).transpose()?;
                let result = instrukt_runner::standing::reserve_manual(
                    &invocation,
                    &instrukt_runner::standing::ManualEntry {
                        now: ctx.clock.now(),
                        config: &config,
                        env: &env,
                        runtimes: &runtimes,
                        entry: &entry,
                        company: args.company.as_ref(),
                        args: args.args.as_deref(),
                        brief: brief.as_deref(),
                    },
                )?;
                ctx.out.json(&result)?;
            } else {
                let token = args
                    .reservation
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("--reservation is required"))?;
                let evidence = args
                    .evidence
                    .as_deref()
                    .map(input)
                    .transpose()?
                    .map(|text| {
                        serde_json::from_str::<instrukt_runner::standing::ManualEvidence>(&text)
                    })
                    .transpose()?;
                if args.not_started {
                    if args.session.is_some() || evidence.is_some() {
                        anyhow::bail!("--not-started takes --reason and optional --stopped");
                    }
                } else if evidence
                    .as_ref()
                    .is_none_or(|e| Some(&e.session) != args.session.as_ref())
                {
                    anyhow::bail!("--session and matching --evidence are required");
                }
                instrukt_runner::standing::bind_manual(
                    &invocation,
                    &instrukt_runner::standing::ManualBinding {
                        config: &config,
                        env: &env,
                        runtimes: &runtimes,
                        procedure: args.procedure.as_str(),
                        token,
                        evidence: evidence.as_ref(),
                        reason: args.reason.as_deref(),
                        stopped: args.stopped.as_ref(),
                        now: ctx.clock.now(),
                    },
                )?;
                ctx.out.json(&serde_json::json!({"reservation":token,"session":args.session.map(|s|s.to_string())}))?;
            }
        }

        EventsCommand::List { domain } => {
            for declaration in catalog.list(domain.as_deref()) {
                let subject = declaration
                    .subject_kind
                    .map_or("any reference", |kind| kind.as_str());
                ctx.out.line(&format!(
                    "{} v{} — {} (subject: {}, delivery: {})",
                    declaration.name,
                    declaration.version,
                    declaration.description,
                    subject,
                    match declaration.delivery_kind {
                        instrukt_core::event_type::DeliveryKind::Occurrence => "occurrence",
                        instrukt_core::event_type::DeliveryKind::State => "state",
                    }
                ))?;
                ctx.out
                    .line(&format!("  instrukt events schema {}", declaration.name))?;
            }
        }
        EventsCommand::Raise { todos, obligation } => {
            let (session, recorded) = crate::authorization::caller_identity(ctx)?;
            let standing_in = match recorded {
                Some(_) => None,
                None => {
                    instrukt_core::config::Configuration::load_at(&ctx.home, &ctx.cwd)?.project()?
                }
            };
            let project = raise_project(recorded.as_ref().map(|(a, _)| a), standing_in)
                .map_err(|door| anyhow::anyhow!(door))?;
            let fleet = crate::wiring::fleet_record(ctx)?;
            let identity = instrukt_runner::fleet_attention::raise(
                &ctx.home,
                fleet.as_ref(),
                &project,
                session.as_ref(),
                &todos,
                &obligation,
                ctx.clock.now(),
            )?;
            instrukt_runner::transport::announce(&ctx.home, ctx.clock.now());
            ctx.out.line(&format!("raised {identity}"))?;
        }
        EventsCommand::Alert { episode, summary } => {
            let (session, recorded) = crate::authorization::caller_identity(ctx)?;
            let caller = standing_alert_caller(session, recorded.as_ref().map(|(a, _)| a))
                .map_err(|door| anyhow::anyhow!(door))?;
            let episode = validate_episode(&episode).map_err(|err| anyhow::anyhow!(err))?;
            let summary = validate_summary(&summary).map_err(|err| anyhow::anyhow!(err))?;
            let env = crate::wiring::environment(ctx)?;
            let runtimes = crate::runtimes::registry();
            let (deep_link, run_id) = match runtimes.adapter(caller.session.runtime.as_str(), &env)
            {
                Ok(adapter) => {
                    let deep_link = instrukt_runner::anomaly::best_effort_thread_link(
                        adapter.as_ref(),
                        &caller.session,
                    );
                    // Proceeding without run_id: operator alert delivery must not be
                    // blocked when runtime state cannot be read to populate same-run
                    // suppression metadata.
                    let run_id = match adapter.read_state(&caller.session) {
                        Ok(thread) => thread.run_id.filter(|id| !id.trim().is_empty()),
                        Err(error) => {
                            tracing::warn!(
                                event = "operator_alert_run_id_lookup_failed",
                                session = %caller.session,
                                error = %error,
                                "continuing operator alert without runtime run_id"
                            );
                            None
                        }
                    };
                    (deep_link, run_id)
                }
                Err(error) => {
                    tracing::warn!(
                        event = "operator_alert_run_id_lookup_failed",
                        session = %caller.session,
                        error = %error,
                        "runtime adapter unavailable while enriching operator alert"
                    );
                    (None, None)
                }
            };
            let now = ctx.clock.now();
            let context = instrukt_runner::events::EmissionContext {
                source: instrukt_core::machine::machine_id(&ctx.home)?.to_string(),
                time: now,
                project_owner: instrukt_runner::events::EventHomeOwner::Unresolved,
                caller_session: Some(caller.session.to_string()),
            };
            let fact = instrukt_runner::events::OperatorAttentionNeeded {
                session: caller.session,
                role: caller.role,
                procedure: Some(caller.procedure),
                home: caller.home,
                episode,
                summary,
                run_id,
                deep_link,
            };
            let envelope = fact.envelope(&context)?;
            let state = instrukt_runner::state::RunnerState::new(&ctx.home);
            match instrukt_runner::event_log::record_outcome(
                &state,
                &envelope,
                instrukt_runner::transport::EventScope::Local,
                now,
            )? {
                instrukt_runner::events::AppendOutcome::Appended => {
                    instrukt_runner::transport::announce(&ctx.home, now);
                    ctx.out.line(&format!("alerted {}", envelope.id))?;
                }
                instrukt_runner::events::AppendOutcome::AlreadyLogged => {
                    ctx.out.line(&format!("already alerted {}", envelope.id))?;
                }
            }
        }
        EventsCommand::Schema { r#type } => {
            let declaration = catalog.get(&r#type).ok_or_else(|| anyhow::anyhow!("unknown event type `{type}`; use `instrukt events list` to discover declared types"))?;
            ctx.out.line(&serde_json::to_string_pretty(declaration)?)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test: failed setup fails the test")]

    use instrukt_core::capabilities::Assignment;
    use instrukt_core::ids::{ProjectSlug, RoleName};

    use super::raise_project;

    fn slug(name: &str) -> ProjectSlug {
        ProjectSlug::parse(name).unwrap()
    }

    fn assigned(project: Option<&str>) -> Assignment {
        Assignment {
            worker: false,
            role: RoleName::parse("sdlc-coordinator").unwrap(),
            project: project.map(slug),
            procedure: None,
            todo: None,
            workspace: None,
            key: "standing".into(),
            platform: false,
            company: None,
            dispatcher: None,
        }
    }

    #[test]
    fn an_assigned_session_raises_in_its_assignments_project_wherever_it_stands() {
        assert_eq!(
            raise_project(Some(&assigned(Some("demo"))), Some(slug("other"))),
            Ok(slug("demo"))
        );
    }

    #[test]
    fn an_assignment_outside_a_project_is_refused_without_falling_back_to_the_directory() {
        assert!(raise_project(Some(&assigned(None)), Some(slug("demo"))).is_err());
    }

    #[test]
    fn a_session_without_an_assignment_raises_in_the_project_it_stands_in() {
        assert_eq!(raise_project(None, Some(slug("demo"))), Ok(slug("demo")));
    }

    #[test]
    fn a_session_without_an_assignment_outside_any_project_is_refused() {
        assert!(raise_project(None, None).is_err());
    }

    #[test]
    fn alert_episode_and_summary_validation_rejects_bad_input() {
        assert_eq!(
            super::validate_episode(" host-upgrade:0.2.0 "),
            Ok("host-upgrade:0.2.0".into())
        );
        assert!(super::validate_episode("   ").is_err());
        assert!(super::validate_episode("has space").is_err());
        assert!(super::validate_episode(&"a".repeat(129)).is_err());

        assert_eq!(
            super::validate_summary(" Host binary upgrade required "),
            Ok("Host binary upgrade required".into())
        );
        assert!(super::validate_summary("   ").is_err());
        assert!(super::validate_summary("line1\nline2").is_err());
        assert!(super::validate_summary("line1\rline2").is_err());
        assert!(super::validate_summary(&"x".repeat(241)).is_err());
    }

    #[test]
    fn alert_caller_admits_standing_sessions_and_refuses_todo_conversation_and_unassigned() {
        let session = instrukt_core::ids::SessionRef::parse("t3:s1").unwrap();
        let proc_id =
            instrukt_core::ids::SnippetId::parse("project/instrukt/procedure/host-upgrade")
                .unwrap();

        let mut standing_platform = assigned(None);
        standing_platform.platform = true;
        standing_platform.procedure = Some(proc_id.clone());
        let caller =
            super::standing_alert_caller(Some(session.clone()), Some(&standing_platform)).unwrap();
        assert_eq!(
            caller.home,
            instrukt_runner::standing::BindingHome::Platform
        );

        let mut standing_project = assigned(Some("demo"));
        standing_project.procedure = Some(proc_id.clone());
        let caller =
            super::standing_alert_caller(Some(session.clone()), Some(&standing_project)).unwrap();
        assert_eq!(
            caller.home,
            instrukt_runner::standing::BindingHome::Project(slug("demo"))
        );

        let mut standing_company = assigned(None);
        standing_company.company = Some(slug("acme"));
        standing_company.procedure = Some(proc_id);
        let caller =
            super::standing_alert_caller(Some(session.clone()), Some(&standing_company)).unwrap();
        assert_eq!(
            caller.home,
            instrukt_runner::standing::BindingHome::Company(slug("acme"))
        );

        // Todo orchestrator/worker refused.
        let mut todo_session = assigned(Some("demo"));
        todo_session.todo = Some("a".repeat(32));
        assert!(super::standing_alert_caller(Some(session.clone()), Some(&todo_session)).is_err());

        // Company conversation (no procedure) refused.
        let mut company_conv = assigned(None);
        company_conv.company = Some(slug("acme"));
        assert!(super::standing_alert_caller(Some(session.clone()), Some(&company_conv)).is_err());

        // Unassigned callers refused.
        assert!(super::standing_alert_caller(Some(session), None).is_err());
        assert!(super::standing_alert_caller(None, None).is_err());
    }
}
