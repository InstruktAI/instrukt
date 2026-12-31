//! Commands on a project's todos from the developer's other computers:
//! applied once, admitted to the todo placed there or to the list, and
//! refused once the todo moved on
//! (`project/instrukt/spec/feature/work/todos`, "One list for all of a
//! developer's computers").

use std::path::PathBuf;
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
    AcceptedDispatch, Claimant, Claims as _, DispatchReservation, Lane, PeerMessage, ProjectRef,
    SessionBinding, SessionBindings as _, TodoKind,
};
use instrukt_runner::transport::NatsClient;
use instrukt_runner::transport::peers::{PeerError, Peers, Question, rights};
use instrukt_runtime::RuntimeRegistry;
use instrukt_test_support::nats::{Grant, NatsServer};
use instrukt_test_support::repo;
use instrukt_todos::evidence::{Actor, StampFact, TodoStatus};
use instrukt_todos::work::{
    Checkout, CreateRequest, RemoteCommand, RemoteError, RemoteOperation, RemoteReply,
    RemoteRequest, ReservedAttempt, Selection, StampRequest, Stay, TodoAddress, TodoId, TodoRecord,
    UpdateRequest, Work, WorkError, publish, send,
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
        repo::git(&root, ["config", "user.name", "Developer"])?;
        repo::git(&root, ["add", "-A"])?;
        repo::git(&root, ["commit", "-q", "-m", "init"])?;
        let origin = dir.path().join("origin.git").display().to_string();
        repo::git(&root, ["init", "-q", "--bare", "-b", "main", &origin])?;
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
            computer: machine(computer)?,
            stay: Some(Stay {
                todo: self.record("placed")?.id,
                generation,
            }),
            build_computer: true,
            operation: operation.into(),
            request: format!("digest of {operation}"),
            session: Some(SessionRef::parse(HERE)?),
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

/// The computer the todo runs on: a clone of its own on `placed/work`.
struct Elsewhere {
    clone: PathBuf,
    todo: TodoId,
    generation: u32,
}

impl Elsewhere {
    fn of(home: &HomeComputer, generation: u32) -> TestResult<Self> {
        let clone = home.dir.path().join(format!("elsewhere-{generation}"));
        let origin = home.dir.path().join("origin.git");
        repo::git(
            home.dir.path(),
            [
                "clone".as_ref(),
                "-q".as_ref(),
                origin.as_os_str(),
                clone.as_os_str(),
            ],
        )?;
        repo::git(&clone, ["checkout", "-q", "-b", "placed/work"])?;
        Ok(Self {
            clone,
            todo: home.record("placed")?.id,
            generation,
        })
    }

    fn commit(&self, message: &str) -> TestResult<Checkout> {
        repo::git(
            &self.clone,
            ["commit", "-q", "--allow-empty", "-m", message],
        )?;
        self.checkout()
    }

    fn checkout(&self) -> TestResult<Checkout> {
        Ok(Checkout::containing(&self.clone)?.ok_or("no checkout")?)
    }

    fn publish(&self, checkout: &Checkout) -> TestResult {
        Ok(publish(checkout, "main", &self.todo, self.generation)?)
    }

    /// Home's answer to `operation` of `session`, given in `checkout`.
    fn ask(
        &self,
        home: &HomeComputer,
        command: &str,
        session: &str,
        checkout: &Checkout,
        operation: RemoteOperation,
    ) -> TestResult<RemoteReply> {
        let request = RemoteRequest {
            project: home.project.slug.clone(),
            todo: Some(self.todo.clone()),
            slug: Some(slug("placed")?),
            identity: None,
            generation: Some(self.generation),
            build_computer: true,
            command: command.into(),
            session: Some(SessionRef::parse(session)?),
            checkout: Some(checkout.clone()),
            operation,
        };
        let question = Question {
            from: machine(LAPTOP)?,
            body: serde_json::to_vec(&request)?,
        };
        let answer = home.work().answer(&home.project, &question)?;
        Ok(serde_json::from_slice(&answer)?)
    }
}

impl HomeComputer {
    /// Where the todo's work branch stands here.
    fn work_branch(&self) -> TestResult<Option<String>> {
        let listed = repo::git(
            &self.project.root,
            [
                "for-each-ref",
                "--format=%(objectname)",
                "refs/heads/placed/work",
            ],
        )?;
        Ok(Some(listed.trim().to_owned()).filter(|tip| !tip.is_empty()))
    }
}

fn is_done(reply: &RemoteReply) -> bool {
    matches!(reply, RemoteReply::Done { .. })
}

/// The todo a repeat brings back, without what its artifacts say.
fn applied(reply: &RemoteReply) -> TestResult<TodoRecord> {
    let RemoteReply::AlreadyApplied {
        todo: Some(todo), ..
    } = reply
    else {
        return Err(format!("not recognised as a repeat: {reply:?}").into());
    };
    Ok(serde_json::from_value(todo["record"].clone())?)
}

fn is_refused(reply: &RemoteReply) -> bool {
    matches!(reply, RemoteReply::Refused { .. })
}

#[test]
fn a_build_started_elsewhere_records_that_checkouts_branch_and_base() -> TestResult {
    let home = HomeComputer::new()?;
    let main = repo::git(&home.project.root, ["rev-parse", "main"])?;
    let elsewhere = Elsewhere::of(&home, home.place_on(LAPTOP)?)?;
    let built = elsewhere.commit("built")?;
    elsewhere.publish(&built)?;

    let started = elsewhere.ask(
        &home,
        "one",
        HERE,
        &built,
        RemoteOperation::Stamp {
            request: StampRequest::BuildStarted,
        },
    )?;

    assert!(is_done(&started), "{started:?}");
    let record = home.record("placed")?;
    assert_eq!(record.branch.as_deref(), Some("placed/work"));
    let base = record.stamps.iter().find_map(|stamp| match &stamp.fact {
        StampFact::BuildStarted { base, .. } => Some(base.as_str()),
        _ => None,
    });
    assert_eq!(base, Some(main.trim()));
    assert_eq!(home.work_branch()?.as_deref(), Some(built.head.as_str()));
    Ok(())
}

#[test]
fn only_published_commits_on_the_todos_own_branch_are_taken() -> TestResult {
    let home = HomeComputer::new()?;
    let main = repo::git(&home.project.root, ["rev-parse", "main"])?;
    let elsewhere = Elsewhere::of(&home, home.place_on(LAPTOP)?)?;
    let first = elsewhere.commit("first")?;
    elsewhere.publish(&first)?;
    let unpublished = elsewhere.commit("second")?;
    let as_main = Checkout {
        branch: "main".into(),
        ..first
    };

    let early = elsewhere.ask(
        &home,
        "one",
        HERE,
        &unpublished,
        RemoteOperation::Stamp {
            request: StampRequest::BuildStarted,
        },
    )?;
    let other = elsewhere.ask(
        &home,
        "two",
        HERE,
        &as_main,
        RemoteOperation::Stamp {
            request: StampRequest::BuildStarted,
        },
    )?;

    assert!(is_refused(&early), "{early:?}");
    assert!(is_refused(&other), "{other:?}");
    assert_eq!(home.work_branch()?, None);
    let main_now = repo::git(&home.project.root, ["rev-parse", "main"])?;
    assert_eq!(main_now, main);
    Ok(())
}

#[test]
fn a_push_from_before_the_todo_continued_here_leaves_its_branch_alone() -> TestResult {
    let home = HomeComputer::new()?;
    let elsewhere = Elsewhere::of(&home, home.place_on(LAPTOP)?)?;
    let first = elsewhere.commit("first")?;
    elsewhere.publish(&first)?;
    let started = elsewhere.ask(
        &home,
        "one",
        HERE,
        &first,
        RemoteOperation::Stamp {
            request: StampRequest::BuildStarted,
        },
    )?;
    assert!(is_done(&started), "{started:?}");

    home.work().place(&home.project, &slug("placed")?, None)?;
    // A plain push of this commit to the work branch would fast-forward it.
    let late = elsewhere.commit("late")?;
    elsewhere.publish(&late)?;
    let reply = elsewhere.ask(
        &home,
        "two",
        HERE,
        &late,
        RemoteOperation::Stamp {
            request: StampRequest::BuildStarted,
        },
    )?;

    assert!(is_refused(&reply), "{reply:?}");
    assert_eq!(home.work_branch()?.as_deref(), Some(first.head.as_str()));
    let published = repo::git(
        &home.project.root,
        ["ls-remote", "origin", "refs/heads/placed/work"],
    )?;
    assert!(!published.contains(late.head.as_str()), "{published}");
    Ok(())
}

#[test]
fn a_command_refused_after_leaving_a_hold_is_refused_again_when_repeated() -> TestResult {
    let home = HomeComputer::configured(
        "  autostart:\n    enabled: true\n    prep: {enabled: true}\n    work: {enabled: false}\n",
    )?;
    let elsewhere = Elsewhere::of(&home, home.place_on(LAPTOP)?)?;
    let built = elsewhere.commit("built")?;
    elsewhere.publish(&built)?;

    let refused = elsewhere.ask(
        &home,
        "one",
        HERE,
        &built,
        RemoteOperation::Stamp {
            request: StampRequest::BuildStarted,
        },
    )?;
    assert!(is_refused(&refused), "{refused:?}");
    assert!(home.record("placed")?.hold.is_some());
    let repeated = elsewhere.ask(
        &home,
        "one",
        HERE,
        &built,
        RemoteOperation::Stamp {
            request: StampRequest::BuildStarted,
        },
    )?;
    assert!(is_refused(&repeated), "{repeated:?}");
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
    /// This record's answer to a command as it travels between computers.
    fn answer(&self, question: &Question) -> TestResult<Vec<u8>> {
        let PeerMessage::Work(command) = serde_json::from_slice(&question.body)? else {
            return Err("not a command on a todo".into());
        };
        let command = Question {
            from: question.from.clone(),
            body: serde_json::to_vec(&command)?,
        };
        Ok(self.work().answer(&self.project, &command)?)
    }

    /// A request to write `text` to the log of `placed`, named `command`.
    fn request(&self, generation: u32, command: &str, text: &str) -> TestResult<RemoteRequest> {
        Ok(RemoteRequest {
            project: self.project.slug.clone(),
            todo: Some(self.record("placed")?.id),
            slug: Some(slug("placed")?),
            identity: None,
            generation: Some(generation),
            build_computer: true,
            command: command.into(),
            session: Some(SessionRef::parse(HERE)?),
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
            home.answer(&question).ok();
            None
        })?;
        assert_eq!(home.log_versions("placed")?, 1);
        questions.answer_next(PATIENCE, |question| home.answer(&question).ok())?;
        Ok(asking.join().map_err(|_| "the asker panicked")??)
    })?;

    assert_eq!(applied(&reply)?.revision, home.record("placed")?.revision);
    assert_eq!(home.log_versions("placed")?, 1);
    Ok(())
}

#[test]
fn a_question_to_a_computer_that_is_not_listening_is_not_waited_for() -> TestResult {
    let laptop_key = KeyPair::new_user();
    let server = NatsServer::granting(&[grant(&laptop_key, LAPTOP)?])?;
    let laptop = connect(&server, &laptop_key, LAPTOP)?;

    let answer = laptop.ask(&machine(HOME)?, b"anyone there?".to_vec(), PATIENCE);

    assert!(matches!(answer, Err(PeerError::Away)), "{answer:?}");
    Ok(())
}

#[test]
fn a_command_sent_while_homes_runner_starts_again_is_recorded() -> TestResult {
    let home = HomeComputer::new()?;
    let generation = home.place_on(LAPTOP)?;
    let request = home.request(generation, "one", "first")?;
    let (home_key, laptop_key) = (KeyPair::new_user(), KeyPair::new_user());
    let server = NatsServer::granting(&[grant(&home_key, HOME)?, grant(&laptop_key, LAPTOP)?])?;
    let laptop = connect(&server, &laptop_key, LAPTOP)?;
    let to = machine(HOME)?;
    let missed = laptop.ask(&to, b"before".to_vec(), PATIENCE);
    assert!(matches!(missed, Err(PeerError::Away)), "{missed:?}");

    let reply = std::thread::scope(|scope| -> TestResult<RemoteReply> {
        let brief = Duration::from_millis(200);
        let asking = scope.spawn(move || send(&laptop, &to, &request, brief, 100));
        let mut questions = connect(&server, &home_key, HOME)?.listen()?;
        while !asking.is_finished() {
            questions.answer_next(brief, |question| home.answer(&question).ok())?;
        }
        Ok(asking.join().map_err(|_| "the asker panicked")??)
    })?;

    // A slow answer has it sent again, and home knows it then.
    let recorded = is_done(&reply) || matches!(reply, RemoteReply::AlreadyApplied { .. });
    assert!(recorded, "{reply:?}");
    assert_eq!(home.log_versions("placed")?, 1);
    Ok(())
}

impl HomeComputer {
    /// This record's answer to `operation` on `todo`, or on the list, from a
    /// session on the laptop that works on no todo there.
    fn list_command(
        &self,
        command: &str,
        session: &str,
        todo: Option<&str>,
        operation: RemoteOperation,
    ) -> TestResult<RemoteReply> {
        self.list_command_of(true, command, session, todo, operation)
    }

    fn list_command_of(
        &self,
        build_computer: bool,
        command: &str,
        session: &str,
        todo: Option<&str>,
        operation: RemoteOperation,
    ) -> TestResult<RemoteReply> {
        let request = RemoteRequest {
            project: self.project.slug.clone(),
            todo: None,
            slug: todo.map(slug).transpose()?,
            identity: None,
            generation: None,
            build_computer,
            command: command.into(),
            session: Some(SessionRef::parse(session)?),
            checkout: None,
            operation,
        };
        let question = Question {
            from: machine(LAPTOP)?,
            body: serde_json::to_vec(&request)?,
        };
        let answer = self.work().answer(&self.project, &question)?;
        Ok(serde_json::from_slice(&answer)?)
    }
}

impl HomeComputer {
    /// Records `session` as the one that drives the todo `placed`.
    fn dispatch(&self, session: &str, worktree: Option<PathBuf>) -> TestResult {
        let (work, placed, owner) = (self.work(), slug("placed")?, RoleName::parse("todo-owner")?);
        work.record_claim(&self.project, &placed, &Claimant::Runner)?;
        let DispatchReservation::Start { key, .. } =
            work.reserve_dispatch(&self.project, &placed, &owner, &Lane::Work)?
        else {
            return Err("the orchestrator was not reserved afresh".into());
        };
        let binding = SessionBinding {
            session: SessionRef::parse(session)?,
            key: key.clone(),
            worktree,
            title: None,
        };
        let accepted = AcceptedDispatch {
            role: owner,
            key,
            binding,
        };
        work.record_dispatch(&self.project, &placed, &accepted)?;
        Ok(())
    }
}

fn creating(name: &str, group: Option<&str>) -> TestResult<RemoteOperation> {
    Ok(RemoteOperation::Create {
        request: CreateRequest {
            slug: slug(name)?,
            content: "Thought of on the laptop.".into(),
            kind: TodoKind::Change,
            icebox: false,
            after: Vec::new(),
            group: group.map(slug).transpose()?,
            schedule: None,
            catch_up: None,
            human_involved: None,
            hold: None,
        },
    })
}

fn logging(text: &str) -> RemoteOperation {
    RemoteOperation::WriteArtifact {
        name: "log".into(),
        content: text.into(),
    }
}

#[test]
fn a_todo_created_from_elsewhere_is_there_once_when_the_answer_was_lost() -> TestResult {
    let home = HomeComputer::new()?;

    let created = home.list_command("one", HERE, None, creating("child", Some("other"))?)?;
    let again = home.list_command("one", HERE, None, creating("child", Some("other"))?)?;
    let reused = home.list_command("one", HERE, None, creating("second", None)?)?;

    assert!(is_done(&created), "{created:?}");
    let child = home.record("child")?;
    assert_eq!(applied(&again)?.id, child.id);
    assert!(is_refused(&reused), "{reused:?}");
    assert_eq!(child.created_by, Actor::Session(SessionRef::parse(HERE)?));
    assert_eq!(child.group.map(|parent| parent.slug), Some(slug("other")?));
    assert!(home.record("second").is_err());
    Ok(())
}

#[test]
fn a_withdrawal_or_rename_from_elsewhere_is_known_when_repeated() -> TestResult {
    let home = HomeComputer::new()?;
    let withdraw = || home.list_command("one", HERE, Some("other"), RemoteOperation::Remove);
    let rename = || {
        let request = UpdateRequest {
            slug: Some(slug("renamed")?),
            ..UpdateRequest::default()
        };
        let update = RemoteOperation::Update { request };
        home.list_command("two", HERE, Some("placed"), update)
    };

    let withdrawn = withdraw()?;
    let renamed = rename()?;
    // The name is given to another todo before the answer is asked for again.
    let taken = home.list_command("three", HERE, None, creating("other", None)?)?;
    let withdrawn_again = withdraw()?;
    let renamed_again = rename()?;

    assert!(is_done(&withdrawn), "{withdrawn:?}");
    assert!(is_done(&renamed), "{renamed:?}");
    assert!(is_done(&taken), "{taken:?}");
    let first = applied(&withdrawn_again)?;
    assert_eq!(first.status, TodoStatus::Removed);
    let second = home.record("other")?;
    assert_ne!(first.id, second.id);
    assert_eq!(second.status, TodoStatus::Active);
    assert_eq!(applied(&renamed_again)?.slug, slug("renamed")?);
    Ok(())
}

#[test]
fn a_session_of_an_ended_stay_cannot_come_back_through_the_list() -> TestResult {
    let home = HomeComputer::new()?;
    let generation = home.place_on(LAPTOP)?;
    home.dispatch(HERE, None)?;
    let while_there = home.list_command("one", HERE, Some("placed"), logging("there"))?;
    home.work().place(&home.project, &slug("placed")?, None)?;

    let earlier = home.list_command("two", HERE, Some("placed"), logging("late"))?;
    let elsewhere = home.list_command("three", HERE, Some("other"), logging("noted"))?;
    let another = home.list_command("four", "t3:another", Some("placed"), logging("noted"))?;

    assert!(is_done(&while_there), "{while_there:?}");
    assert!(is_refused(&earlier), "{earlier:?}");
    assert!(is_done(&elsewhere), "{elsewhere:?}");
    assert!(is_done(&another), "{another:?}");
    assert!(generation > 0);
    Ok(())
}

#[test]
fn a_computer_that_is_no_build_computer_learns_nothing_of_the_list() -> TestResult {
    let home = HomeComputer::new()?;
    let ask = |todo, operation| home.list_command_of(false, "one", HERE, todo, operation);
    let listing = RemoteOperation::List {
        selection: Selection::Active,
    };

    let known = ask(Some("other"), RemoteOperation::Show)?;
    let unknown = ask(Some("unknown"), RemoteOperation::Show)?;

    assert!(is_refused(&known), "{known:?}");
    assert_eq!(known, unknown);
    assert_eq!(known, ask(None, listing)?);
    assert_eq!(known, ask(None, creating("child", None)?)?);
    assert!(home.record("child").is_err());
    Ok(())
}

#[test]
fn naming_a_stay_opens_nothing_but_that_todo() -> TestResult {
    let home = HomeComputer::new()?;
    let generation = home.place_on(LAPTOP)?;
    let placed = home.record("placed")?.id;
    let commit = CommitSha::parse(repo::git(&home.project.root, ["rev-parse", "HEAD"])?.trim())
        .map_err(|error| error.to_string())?;
    let raise = |todo: &str| -> TestResult<RemoteOperation> {
        Ok(RemoteOperation::Raise {
            todos: vec![slug(todo)?],
            obligation: "Overlaps.".into(),
        })
    };
    // Each is asked by a computer that is no build computer, under a stay.
    let ask = |todo: &TodoId, operation: RemoteOperation| -> TestResult<RemoteReply> {
        let request = RemoteRequest {
            project: home.project.slug.clone(),
            todo: Some(todo.clone()),
            slug: Some(slug("placed")?),
            identity: None,
            generation: Some(generation),
            build_computer: false,
            command: "one".into(),
            session: Some(SessionRef::parse(HERE)?),
            checkout: None,
            operation,
        };
        let question = Question {
            from: machine(LAPTOP)?,
            body: serde_json::to_vec(&request)?,
        };
        let answer = home.work().answer(&home.project, &question)?;
        Ok(serde_json::from_slice(&answer)?)
    };
    let invented = TodoId::parse(&"0".repeat(32)).ok_or("an identity")?;
    let list = || RemoteOperation::List {
        selection: Selection::Active,
    };

    for operation in [
        list(),
        creating("child", None)?,
        RemoteOperation::Reactivate {
            key: "other".into(),
        },
        RemoteOperation::ReviewEvidence {
            commit: commit.clone(),
        },
        RemoteOperation::KnownIssues,
        RemoteOperation::KeepKnownIssue {
            signal: "a signal".into(),
            reason: "Known.".into(),
        },
        raise("other")?,
    ] {
        let reply = ask(&placed, operation.clone())?;
        assert!(is_refused(&reply), "{operation:?}: {reply:?}");
    }
    for operation in [list(), raise("placed")?, RemoteOperation::Show] {
        let reply = ask(&invented, operation.clone())?;
        assert!(is_refused(&reply), "{operation:?}: {reply:?}");
    }
    let shown = ask(&placed, RemoteOperation::Show)?;
    assert!(is_done(&shown), "{shown:?}");
    assert!(home.record("child").is_err());
    Ok(())
}

#[test]
fn a_server_vouches_for_no_one_once_a_key_can_do_one_thing_too_many() -> TestResult {
    let ask = "instrukt.peers.v1.ask";
    let answer = "instrukt.peers.v1.answer";
    let own: (&[String], &[String]) = (&[], &[]);
    let speaks = [
        [format!("{ask}.{HOME}.*.*")],
        [format!("{answer}.{HOME}.*.*")],
    ];
    let hears = [[format!("{ask}.*.*.*")], [format!("{answer}.*.*.*")]];
    let vouched = |(publish, subscribe): (&[String], &[String])| -> TestResult<bool> {
        let key = KeyPair::new_user();
        let mut granted = grant(&key, HOME)?;
        granted.publish.extend_from_slice(publish);
        granted.subscribe.extend_from_slice(subscribe);
        let server = NatsServer::granting(&[granted])?;
        Ok(connect(&server, &key, HOME)?.vouched()?)
    };

    assert!(vouched(own)?);
    for one in &speaks {
        assert!(!vouched((one, &[]))?, "it may say {one:?}");
    }
    for one in &hears {
        assert!(!vouched((&[], one))?, "it may hear {one:?}");
    }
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

#[test]
fn a_worker_elsewhere_completes_once_with_the_commits_it_made() -> TestResult {
    const ORCHESTRATOR: &str = "t3:orchestrator-elsewhere";
    const WORKER: &str = "t3:builder-elsewhere";
    let home = HomeComputer::new()?;
    let placed = slug("placed")?;
    let elsewhere = Elsewhere::of(&home, home.place_on(LAPTOP)?)?;
    let start = elsewhere.checkout()?;
    elsewhere.publish(&start)?;
    let builder = RoleName::parse("builder")?;
    // The orchestrator elsewhere holds the claim of this computer.
    let work = home.work();
    home.dispatch(ORCHESTRATOR, Some(start.root.clone()))?;

    let reserving = RemoteOperation::ReserveAttempt {
        role: builder.clone(),
        procedure: None,
        args: None,
        brief: "Build it.".into(),
        selection: None,
    };
    let reserved = elsewhere.ask(&home, "reserve", ORCHESTRATOR, &start, reserving)?;
    let RemoteReply::Done { result } = reserved else {
        return Err(format!("not reserved: {reserved:?}").into());
    };
    let ReservedAttempt { assignment, .. } = serde_json::from_value(result)?;
    let binding = RemoteOperation::BindAttempt {
        role: builder.clone(),
        attempt: assignment.attempt,
        session: SessionRef::parse(WORKER)?,
        worktree: assignment.worktree.clone(),
        branch: assignment.branch.clone(),
        base: assignment.base.clone(),
    };
    let bound = elsewhere.ask(&home, "bind", ORCHESTRATOR, &start, binding)?;
    assert!(is_done(&bound), "{bound:?}");
    let hiring = RemoteOperation::ReserveAttempt {
        role: builder.clone(),
        procedure: None,
        args: None,
        brief: "Do my work.".into(),
        selection: None,
    };
    let beyond_its_role = elsewhere.ask(&home, "hire", WORKER, &start, hiring)?;
    assert!(
        matches!(&beyond_its_role, RemoteReply::Refused { reason } if reason.contains("assignment-write")),
        "{beyond_its_role:?}"
    );
    let first = elsewhere.commit("first")?;
    let second = elsewhere.commit("second")?;
    elsewhere.publish(&second)?;
    let dirty = Checkout {
        unsettled: Some("uncommitted changes".into()),
        ..second.clone()
    };

    let complete = |command: &str, checkout: &Checkout| {
        elsewhere.ask(
            &home,
            command,
            WORKER,
            checkout,
            RemoteOperation::Stamp {
                request: StampRequest::RoleComplete,
            },
        )
    };
    let unsettled = complete("early", &dirty)?;
    assert!(is_refused(&unsettled), "{unsettled:?}");
    let completed = complete("complete", &second)?;
    assert!(is_done(&completed), "{completed:?}");
    // Its answer was lost, and the record changed before the repeat.
    work.write_artifact(&home.project, &placed, "log", "written here")?;
    let repeated = complete("complete", &second)?;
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
    let made = vec![second.head.clone(), first.head];
    assert_eq!(completions, [(&made, &Some(second.head))]);
    let released = record
        .bindings
        .iter()
        .any(|binding| binding.role == builder && binding.attempt.released_at.is_some());
    assert!(released);
    Ok(())
}
