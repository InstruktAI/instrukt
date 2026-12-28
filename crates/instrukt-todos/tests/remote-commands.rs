//! Commands on a todo from the computer it is placed on: applied once,
//! confined to that todo and that computer, and refused once the todo moved
//! on (`project/instrukt/spec/feature/work/todos`, "Commands from the
//! computer a todo runs on").

use std::sync::Arc;

use instrukt_core::config::{
    Env, GLOBAL_SCHEMA_VERSION, NativeCapabilities, PROJECT_SCHEMA_VERSION, RuntimeDeclaration,
    install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef, TodoSlug};
use instrukt_core::machine::MachineId;
use instrukt_runner::interfaces::{ProjectRef, TodoKind};
use instrukt_runtime::RuntimeRegistry;
use instrukt_test_support::repo;
use instrukt_todos::evidence::Actor;
use instrukt_todos::work::{
    CreateRequest, RemoteCommand, TodoAddress, TodoRecord, Work, WorkError,
};
use jiff::Timestamp;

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
        static DECLARED: [&RuntimeDeclaration; 1] = [&T3];
        install_runtime_declarations(&DECLARED);
        let dir = fsx::temp_dir(&tempfile::Builder::new())?;
        let root = dir.path().join("repo");
        fsx::create_dir_all(dir.path().join("home/.instrukt"))?;
        fsx::create_dir_all(&root)?;
        fsx::write(
            dir.path().join("home/.instrukt/instrukt.yaml"),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules:\n  todos: true\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\nrunner:\n  runtime: t3\n"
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
