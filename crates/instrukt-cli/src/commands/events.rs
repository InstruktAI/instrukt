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
            let env = crate::wiring::environment(ctx)?;
            let runtimes = crate::runtimes::registry();
            let now = ctx.clock.now();
            let (event_id, outcome) = instrukt_runner::standing::alert(
                &ctx.home,
                &env,
                &runtimes,
                instrukt_runner::standing::StandingAlertRequest {
                    session: caller.session,
                    role: caller.role,
                    procedure: caller.procedure,
                    home: caller.home,
                    episode: &episode,
                    summary: &summary,
                },
                now,
            )?;
            match outcome {
                instrukt_runner::events::AppendOutcome::Appended => {
                    instrukt_runner::transport::announce(&ctx.home, now);
                    ctx.out.line(&format!("alerted {event_id}"))?;
                }
                instrukt_runner::events::AppendOutcome::AlreadyLogged => {
                    ctx.out.line(&format!("already alerted {event_id}"))?;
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

    fn standing_session() -> instrukt_core::ids::SessionRef {
        instrukt_core::ids::SessionRef::parse("t3:s1").unwrap()
    }

    fn standing_procedure() -> instrukt_core::ids::SnippetId {
        instrukt_core::ids::SnippetId::parse("project/instrukt/procedure/host-upgrade").unwrap()
    }

    #[test]
    fn alert_caller_admits_platform_standing_session() {
        let mut assignment = assigned(None);
        assignment.platform = true;
        assignment.procedure = Some(standing_procedure());
        let caller =
            super::standing_alert_caller(Some(standing_session()), Some(&assignment)).unwrap();
        assert_eq!(
            caller.home,
            instrukt_runner::standing::BindingHome::Platform
        );
    }

    #[test]
    fn alert_caller_admits_project_standing_session() {
        let mut assignment = assigned(Some("demo"));
        assignment.procedure = Some(standing_procedure());
        let caller =
            super::standing_alert_caller(Some(standing_session()), Some(&assignment)).unwrap();
        assert_eq!(
            caller.home,
            instrukt_runner::standing::BindingHome::Project(slug("demo"))
        );
    }

    #[test]
    fn alert_caller_admits_company_standing_session() {
        let mut assignment = assigned(None);
        assignment.company = Some(slug("acme"));
        assignment.procedure = Some(standing_procedure());
        let caller =
            super::standing_alert_caller(Some(standing_session()), Some(&assignment)).unwrap();
        assert_eq!(
            caller.home,
            instrukt_runner::standing::BindingHome::Company(slug("acme"))
        );
    }

    #[test]
    fn alert_caller_refuses_todo_session() {
        let mut assignment = assigned(Some("demo"));
        assignment.todo = Some("a".repeat(32));
        assert!(super::standing_alert_caller(Some(standing_session()), Some(&assignment)).is_err());
    }

    #[test]
    fn alert_caller_refuses_company_conversation_without_procedure() {
        let mut assignment = assigned(None);
        assignment.company = Some(slug("acme"));
        assert!(super::standing_alert_caller(Some(standing_session()), Some(&assignment)).is_err());
    }

    #[test]
    fn alert_caller_refuses_session_without_assignment() {
        assert!(super::standing_alert_caller(Some(standing_session()), None).is_err());
    }

    #[test]
    fn alert_caller_refuses_caller_without_session() {
        assert!(super::standing_alert_caller(None, None).is_err());
    }
}
