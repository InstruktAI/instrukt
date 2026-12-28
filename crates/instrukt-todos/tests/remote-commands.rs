//! Commands on a todo from the computer it is placed on: applied once,
//! confined to that todo and that computer, and refused once the todo moved
//! on (`project/instrukt/spec/feature/work/todos`, "Commands from the
//! computer a todo runs on").

use std::sync::Arc;
use std::time::Duration;

use instrukt_core::config::{
    Env, GLOBAL_SCHEMA_VERSION, NativeCapabilities, NatsSettings, PROJECT_SCHEMA_VERSION,
    RuntimeDeclaration, install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::machine::MachineId;
use instrukt_runner::interfaces::{
    AcceptedDispatch, Claimant, Claims as _, DispatchReservation, Lane, ProjectRef, SessionBinding,
    SessionBindings as _, TodoKind,
};
use instrukt_runner::transport::NatsClient;
use instrukt_runner::transport::peers::{PeerError, Peers, Question, rights};
use instrukt_runtime::RuntimeRegistry;
use instrukt_test_support::nats::{Grant, NatsServer};
use instrukt_test_support::repo;
use instrukt_todos::evidence::{Actor, StampFact};
use instrukt_todos::work::{
    Checkout, CreateRequest, RemoteCommand, RemoteError, RemoteOperation, RemoteReply,
    RemoteRequest, StampRequest, TodoAddress, TodoRecord, Work, WorkError, send,
};
use jiff::Timestamp;
use nkeys::KeyPair;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

static T3: RuntimeDeclaration = RuntimeDeclaration {
    name: "t3",
    purges_threads: false,
    worktree_create: true,
    worktree_attach: true,
    cold_text_source: true,
    link: false,
    notify: false,
    unattended_agent_selection: false,
    native_capabilities: NativeCapabilities {
        shared_delegation: true,
        worktree_attach: true,
        agent_selection: true,
    },
    turn_files: None,
    shipped_yaml: "",
    legacy_history_normalizer: None,
};

const HERE: &str = "t3:worker-elsewhere";

struct HomeComputer {
    dir: tempfile::TempDir,
    project: ProjectRef,
}

impl HomeComputer {
    /// A home computer recording the todos `placed` and `other`.
    fn new() -> TestResult<Self> {
        Self::configured("")
    }

    /// One whose runner settings end with `runner`.
    fn configured(runner: &str) -> TestResult<Self> {
        static DECLARED: [&RuntimeDeclaration; 1] = [&T3];
        install_runtime_declarations(&DECLARED);
        let dir = fsx::temp_dir(&tempfile::Builder::new())?;
        let root = dir.path().join("repo");
        fsx::create_dir_all(dir.path().join("home/.instrukt"))?;
        fsx::create_dir_all(&root)?;
        fsx::write(
            dir.path().join("home/.instrukt/instrukt.yaml"),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules:\n  todos: true\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\nrunner:\n  runtime: t3\n{runner}"
            ),
        )?;
        fsx::write(
            root.join("instrukt.yaml"),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ngithub:\n  repository: acme/demo\n"
            ),
        )?;
        repo::git(&root, ["init", "-q", "-b", "main"])?;
        repo::git(&root, ["add", "-A"])?;
        repo::git(&root, ["commit", "-q", "-m", "init"])?;
        let origin = dir.path().join("origin.git").display().to_string();
        repo::git(&root, ["init", "-q", "--bare", &origin])?;
        repo::git(&root, ["remote", "add", "origin", &origin])?;
        repo::git(&root, ["push", "-q", "-u", "origin", "main"])?;
        let computer = Self {
            project: ProjectRef {
                slug: ProjectSlug::parse("demo")?,
                root,
            },
            dir,
        };
        for name in ["placed", "other"] {
            computer.work().create(
                &computer.project,
                CreateRequest {
                    slug: slug(name)?,
                    content: "Initial intent.".into(),
                    kind: TodoKind::Change,
                    icebox: false,
                    after: Vec::new(),
                    group: None,
                    schedule: None,
                    catch_up: None,
                    human_involved: None,
                    hold: None,
                },
            )?;
        }
        Ok(computer)
    }

    fn work(&self) -> Work {
        Work::new(
            Home::at_user_home(self.dir.path().join("home")),
            Env::from_pairs([("GIT_AUTHOR_NAME", "Dev")]),
            Arc::new(|| Timestamp::UNIX_EPOCH),
            RuntimeRegistry::default(),
        )
    }

    /// Places the todo `placed` on `computer`; its new generation.
    fn place_on(&self, computer: &str) -> TestResult<u32> {
        let computer = machine(computer)?;
        Ok(self
            .work()
            .place(&self.project, &slug("placed")?, Some(&computer))?)
    }

    fn record(&self, name: &str) -> TestResult<TodoRecord> {
        let address = TodoAddress {
            slug: slug(name)?,
            identity: None,
        };
        Ok(self.work().show(&self.project, &address)?.record)
    }

    /// A command from `computer` on the todo `placed`, named `operation`.
    fn command(
        &self,
        computer: &str,
        generation: u32,
        operation: &str,
    ) -> TestResult<RemoteCommand> {
        Ok(RemoteCommand {
            todo: self.record("placed")?.id,
            computer: machine(computer)?,
            generation,
            operation: operation.into(),
            request: format!("digest of {operation}"),
            session: SessionRef::parse(HERE)?,
            checkout: None,
            selection: None,
        })
    }

    /// What writing `text` as `command` to `todo`'s log gives.
    fn write_log(
        &self,
        command: RemoteCommand,
        todo: &str,
        text: &str,
    ) -> TestResult<Result<(), WorkError>> {
        Ok(self
            .work()
            .for_remote(command)
            .write_artifact(&self.project, &slug(todo)?, "log", text)
            .map(|_| ()))
    }

    fn log_versions(&self, todo: &str) -> TestResult<usize> {
        Ok(self
            .record(todo)?
            .artifact("log")
            .map_or(0, |log| log.versions.len()))
    }
}

fn slug(name: &str) -> TestResult<TodoSlug> {
    Ok(TodoSlug::parse(name)?)
}

fn machine(name: &str) -> TestResult<MachineId> {
    MachineId::parse(name).ok_or_else(|| format!("`{name}` is no computer").into())
}

const LAPTOP: &str = "aaaaaaaaaaaaaaaa";
const STRANGER: &str = "bbbbbbbbbbbbbbbb";

/// Why `result` was refused.
fn refusal(result: Result<(), WorkError>) -> TestResult<String> {
    match result {
        Err(WorkError::Refused(reason)) => Ok(reason),
        other => Err(format!("not refused: {other:?}").into()),
    }
}

#[test]
fn a_command_repeated_after_other_changes_is_applied_once_under_its_own_session() -> TestResult {
    let home = HomeComputer::new()?;
    let generation = home.place_on(LAPTOP)?;
    let first = home.command(LAPTOP, generation, "one")?;
    home.write_log(first.clone(), "placed", "first")??;
    let recorded_at = home.record("placed")?.revision;
    let second = home.command(LAPTOP, generation, "two")?;
    home.write_log(second, "placed", "second")??;

    let repeated = home.write_log(first, "placed", "first")?;

    assert!(
        matches!(repeated, Err(WorkError::AlreadyApplied { revision }) if revision == recorded_at),
        "{repeated:?}"
    );
    let record = home.record("placed")?;
    let log = record.artifact("log").ok_or("no log was written")?;
    let written: Vec<_> = log
        .versions
        .iter()
        .map(|version| (version.content.as_deref(), &version.writer))
        .collect();
    let writer = Actor::Session(SessionRef::parse(HERE)?);
    assert_eq!(
        written,
        [(Some("first"), &writer), (Some("second"), &writer)]
    );
    Ok(())
}

#[test]
fn a_command_name_covers_one_command_only() -> TestResult {
    let home = HomeComputer::new()?;
    let generation = home.place_on(LAPTOP)?;
    let first = home.command(LAPTOP, generation, "one")?;
    home.write_log(first.clone(), "placed", "first")??;

    let different = RemoteCommand {
        request: "digest of something else".into(),
        ..first
    };

    refusal(home.write_log(different, "placed", "changed")?)?;
    assert_eq!(home.log_versions("placed")?, 1);
    Ok(())
}

#[test]
fn a_computer_reaches_only_the_todo_placed_on_it() -> TestResult {
    let home = HomeComputer::new()?;
    let generation = home.place_on(LAPTOP)?;
    let laptop = home.command(LAPTOP, generation, "one")?;
    let stranger = home.command(STRANGER, generation, "two")?;
    let other = TodoAddress {
        slug: slug("other")?,
        identity: None,
    };

    let from_stranger = refusal(home.write_log(stranger, "placed", "text")?)?;
    let on_other = refusal(home.write_log(laptop.clone(), "other", "text")?)?;
    let on_unknown = refusal(home.write_log(laptop.clone(), "unknown", "text")?)?;
    let read = home.work().for_remote(laptop).show(&home.project, &other);
    let reading_other = refusal(read.map(|_| ()))?;

    // No refusal tells the sender which todos exist here.
    assert_eq!(from_stranger, on_other);
    assert_eq!(on_other, on_unknown);
    assert_eq!(on_other, reading_other);
    assert_eq!(home.log_versions("placed")?, 0);
    assert_eq!(home.log_versions("other")?, 0);
    Ok(())
}

#[test]
fn once_the_todo_continued_here_commands_from_before_change_nothing() -> TestResult {
    let home = HomeComputer::new()?;
    let generation = home.place_on(LAPTOP)?;
    let first = home.command(LAPTOP, generation, "one")?;
    home.write_log(first.clone(), "placed", "first")??;

    home.work().place(&home.project, &slug("placed")?, None)?;
    let before = home.record("placed")?.revision;
    let late = home.command(LAPTOP, generation, "two")?;
    refusal(home.write_log(late, "placed", "late")?)?;
    refusal(home.write_log(first, "placed", "first")?)?;
    // Placed there again, the todo still refuses what the first stay sent.
    let again = home.place_on(LAPTOP)?;
    let later = home.command(LAPTOP, generation, "three")?;
    refusal(home.write_log(later, "placed", "later")?)?;

    assert!(again > generation);
    assert_eq!(home.record("placed")?.revision, before);
    assert_eq!(home.log_versions("placed")?, 1);
    Ok(())
}

/// The clean checkout on `placed/work` that the session elsewhere works in,
/// one commit past main, as that computer reports it. Its commit is here,
/// its folder is not.
fn checkout_elsewhere(home: &HomeComputer) -> TestResult<Checkout> {
    let root = &home.project.root;
    repo::git(root, ["checkout", "-q", "-b", "placed/work"])?;
    repo::git(root, ["commit", "-q", "--allow-empty", "-m", "built"])?;
    let head = CommitSha::parse(repo::git(root, ["rev-parse", "HEAD"])?.trim())?;
    repo::git(root, ["checkout", "-q", "main"])?;
    repo::git(root, ["branch", "-q", "-D", "placed/work"])?;
    Ok(Checkout {
        root: "/elsewhere/placed".into(),
        branch: "placed/work".into(),
        head,
        unsettled: None,
    })
}

impl HomeComputer {
    fn start_build(&self, command: RemoteCommand) -> TestResult<Result<(), WorkError>> {
        let cwd = command
            .checkout
            .as_ref()
            .map(|checkout| checkout.root.clone())
            .ok_or("the command carries no checkout")?;
        Ok(self
            .work()
            .for_remote(command)
            .stamp(
                &self.project,
                &slug("placed")?,
                &StampRequest::BuildStarted,
                &cwd,
                None,
            )
            .map(|_| ()))
    }
}

#[test]
fn a_build_started_elsewhere_records_that_checkouts_branch_and_base() -> TestResult {
    let home = HomeComputer::new()?;
    let main = repo::git(&home.project.root, ["rev-parse", "main"])?;
    let generation = home.place_on(LAPTOP)?;
    let mut command = home.command(LAPTOP, generation, "one")?;
    command.checkout = Some(checkout_elsewhere(&home)?);

    home.start_build(command)??;

    let record = home.record("placed")?;
    assert_eq!(record.branch.as_deref(), Some("placed/work"));
    let started = record.stamps.iter().find_map(|stamp| match &stamp.fact {
        StampFact::BuildStarted { base, .. } => Some(base.as_str()),
        _ => None,
    });
    assert_eq!(started, Some(main.trim()));
    Ok(())
}

#[test]
fn a_command_refused_after_leaving_a_hold_is_refused_again_when_repeated() -> TestResult {
    let home = HomeComputer::configured(
        "  autostart:\n    enabled: true\n    prep: {enabled: true}\n    work: {enabled: false}\n",
    )?;
    let generation = home.place_on(LAPTOP)?;
    let mut command = home.command(LAPTOP, generation, "one")?;
    command.checkout = Some(checkout_elsewhere(&home)?);

    refusal(home.start_build(command.clone())?)?;
    assert!(home.record("placed")?.hold.is_some());
    refusal(home.start_build(command)?)?;
    Ok(())
}

const HOME: &str = "cccccccccccccccc";
/// Long enough for a loaded computer to answer; reached only when nothing
/// answers, which is what the refused askers wait for.
const PATIENCE: Duration = Duration::from_secs(20);
const SILENCE: Duration = Duration::from_secs(2);

fn connect(server: &NatsServer, key: &KeyPair, computer: &str) -> TestResult<Peers> {
    let client = NatsClient::connect_local(&NatsSettings {
        local: server.url.clone(),
        cluster: None,
        seed: key.seed()?,
    })?;
    Ok(Peers::new(client, machine(computer)?))
}

fn grant<'a>(key: &'a KeyPair, computer: &str) -> TestResult<Grant<'a>> {
    let rights = rights(&machine(computer)?);
    Ok(Grant {
        key,
        publish: rights.publish.into(),
        subscribe: rights.subscribe.into(),
    })
}

impl HomeComputer {
    /// A request to write `text` to the log of `placed`, named `command`.
    fn request(&self, generation: u32, command: &str, text: &str) -> TestResult<RemoteRequest> {
        Ok(RemoteRequest {
            todo: self.record("placed")?.id,
            slug: slug("placed")?,
            generation,
            command: command.into(),
            session: SessionRef::parse(HERE)?,
            checkout: None,
            operation: RemoteOperation::WriteArtifact {
                name: "log".into(),
                content: text.into(),
            },
        })
    }
}

#[test]
fn a_command_whose_answer_is_lost_on_the_way_is_recorded_once() -> TestResult {
    let home = HomeComputer::new()?;
    let generation = home.place_on(LAPTOP)?;
    let request = home.request(generation, "one", "first")?;
    let (home_key, laptop_key) = (KeyPair::new_user(), KeyPair::new_user());
    let server = NatsServer::granting(&[grant(&home_key, HOME)?, grant(&laptop_key, LAPTOP)?])?;
    let mut questions = connect(&server, &home_key, HOME)?.listen()?;
    let laptop = connect(&server, &laptop_key, LAPTOP)?;

    let reply = std::thread::scope(|scope| -> TestResult<RemoteReply> {
        let asking = scope.spawn(move || {
            let home = MachineId::parse(HOME).ok_or(PeerError::Unconfirmed);
            home.map_err(RemoteError::Peer)
                .and_then(|home| send(&laptop, &home, &request, SILENCE, 10))
        });
        // The first answer never leaves home; the record holds the change.
        questions.answer_next(PATIENCE, |question| {
            home.work().answer(&home.project, &question).ok();
            None
        })?;
        assert_eq!(home.log_versions("placed")?, 1);
        questions.answer_next(PATIENCE, |question| {
            home.work().answer(&home.project, &question).ok()
        })?;
        Ok(asking.join().map_err(|_| "the asker panicked")??)
    })?;

    let revision = home.record("placed")?.revision;
    assert_eq!(reply, RemoteReply::AlreadyApplied { revision });
    assert_eq!(home.log_versions("placed")?, 1);
    Ok(())
}

#[test]
fn a_key_without_the_grant_of_a_computer_never_reaches_the_home_computer() -> TestResult {
    let home = HomeComputer::new()?;
    let generation = home.place_on(LAPTOP)?;
    let body = serde_json::to_vec(&home.request(generation, "one", "forged")?)?;
    let (home_key, stranger_key, company_key) = (
        KeyPair::new_user(),
        KeyPair::new_user(),
        KeyPair::new_user(),
    );
    let server = NatsServer::granting(&[
        grant(&home_key, HOME)?,
        grant(&stranger_key, STRANGER)?,
        Grant {
            key: &company_key,
            publish: vec!["company.sign_in.asked".into()],
            subscribe: vec!["company.sign_in.returned".into()],
        },
    ])?;
    let mut questions = connect(&server, &home_key, HOME)?.listen()?;
    let of = machine(HOME)?;

    // Each names itself the computer the todo is placed on.
    for key in [&stranger_key, &company_key] {
        let forged = connect(&server, key, LAPTOP)?.ask(&of, body.clone(), SILENCE);
        assert!(matches!(forged, Err(PeerError::Unconfirmed)), "{forged:?}");
    }
    // The first question home hears is one asked under its sender's own name.
    let stranger = connect(&server, &stranger_key, STRANGER)?;
    std::thread::scope(|scope| -> TestResult {
        let asking = scope.spawn(move || stranger.ask(&of, b"own name".to_vec(), PATIENCE));
        let mut heard = None;
        questions.answer_next(PATIENCE, |question| {
            heard = Some(question.clone());
            Some(question.body)
        })?;
        let heard = heard.ok_or("home heard nothing")?;
        assert_eq!(heard.from, machine(STRANGER)?);
        assert_eq!(heard.body, b"own name");
        assert_eq!(
            asking.join().map_err(|_| "the asker panicked")??,
            b"own name"
        );
        Ok(())
    })?;
    assert_eq!(home.log_versions("placed")?, 0);
    Ok(())
}

/// Commits `message` on `placed/work` from the head of `checkout`, as the
/// session elsewhere does and publishes; the commit is known here.
fn commit_elsewhere(
    home: &HomeComputer,
    checkout: &Checkout,
    message: &str,
) -> TestResult<Checkout> {
    let root = &home.project.root;
    let tree = format!("{}^{{tree}}", checkout.head);
    let made = repo::git(
        root,
        [
            "commit-tree",
            &tree,
            "-p",
            checkout.head.as_str(),
            "-m",
            message,
        ],
    )?;
    Ok(Checkout {
        head: CommitSha::parse(made.trim())?,
        ..checkout.clone()
    })
}

#[test]
fn a_worker_elsewhere_completes_once_with_the_commits_it_made() -> TestResult {
    let home = HomeComputer::new()?;
    let placed = slug("placed")?;
    let start = checkout_elsewhere(&home)?;
    let (owner, builder) = (RoleName::parse("todo-owner")?, RoleName::parse("builder")?);
    // The orchestrator elsewhere holds the claim of this computer.
    let work = home.work();
    let generation = home.place_on(LAPTOP)?;
    work.record_claim(&home.project, &placed, &Claimant::Runner)?;
    let DispatchReservation::Start { key, .. } =
        work.reserve_dispatch(&home.project, &placed, &owner, &Lane::Work)?
    else {
        return Err("the orchestrator was not reserved afresh".into());
    };
    let orchestrator = SessionRef::parse("t3:orchestrator-elsewhere")?;
    work.record_dispatch(
        &home.project,
        &placed,
        &AcceptedDispatch {
            role: owner,
            key: key.clone(),
            binding: SessionBinding {
                session: orchestrator.clone(),
                key,
                worktree: Some(start.root.clone()),
                title: None,
            },
        },
    )?;
    let ask = |name: &str, session: &SessionRef, checkout: &Checkout, operation| {
        let request = RemoteRequest {
            todo: home.record("placed")?.id,
            slug: placed.clone(),
            generation,
            command: name.into(),
            session: session.clone(),
            checkout: Some(checkout.clone()),
            operation,
        };
        let question = Question {
            from: machine(LAPTOP)?,
            body: serde_json::to_vec(&request)?,
        };
        let answer = home.work().answer(&home.project, &question)?;
        TestResult::Ok(serde_json::from_slice::<RemoteReply>(&answer)?)
    };

    let reserved = ask(
        "reserve",
        &orchestrator,
        &start,
        RemoteOperation::ReserveAttempt {
            role: builder.clone(),
            procedure: None,
            args: None,
            brief: "Build it.".into(),
            selection: None,
        },
    )?;
    let RemoteReply::AttemptReserved { assignment } = reserved else {
        return Err(format!("not reserved: {reserved:?}").into());
    };
    let worker = SessionRef::parse("t3:builder-elsewhere")?;
    let bound = ask(
        "bind",
        &orchestrator,
        &start,
        RemoteOperation::BindAttempt {
            role: builder.clone(),
            attempt: assignment.attempt,
            session: worker.clone(),
            worktree: assignment.worktree.clone(),
            branch: assignment.branch.clone(),
            base: assignment.base.clone(),
        },
    )?;
    assert_eq!(bound, RemoteReply::Recorded);
    let first = commit_elsewhere(&home, &start, "first")?;
    let second = commit_elsewhere(&home, &first, "second")?;
    let dirty = Checkout {
        unsettled: Some("uncommitted changes".into()),
        ..second.clone()
    };

    let unsettled = ask("early", &worker, &dirty, RemoteOperation::CompleteRole)?;
    assert!(
        matches!(unsettled, RemoteReply::Refused { .. }),
        "{unsettled:?}"
    );
    let completed = ask("complete", &worker, &second, RemoteOperation::CompleteRole)?;
    assert_eq!(completed, RemoteReply::Recorded);
    // Its answer was lost, and the record changed before the repeat.
    work.write_artifact(&home.project, &placed, "log", "written here")?;
    let repeated = ask("complete", &worker, &second, RemoteOperation::CompleteRole)?;
    assert!(
        matches!(repeated, RemoteReply::AlreadyApplied { .. }),
        "{repeated:?}"
    );

    let record = home.record("placed")?;
    let completions: Vec<_> = record
        .stamps
        .iter()
        .filter_map(|stamp| match &stamp.fact {
            StampFact::RoleComplete { commits, head, .. } => Some((commits, head)),
            _ => None,
        })
        .collect();
    let made = vec![second.head.clone(), first.head.clone()];
    assert_eq!(completions, [(&made, &Some(second.head.clone()))]);
    let released = record
        .bindings
        .iter()
        .any(|binding| binding.role == builder && binding.attempt.released_at.is_some());
    assert!(released);
    Ok(())
}
