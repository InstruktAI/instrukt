//! Product feedback on its real stores: which curator starts a wake retires,
//! and what installation leaves of a reader it cannot use.
#[path = "support/input_adapter.rs"]
mod input_adapter;

#[path = "support/runtime_declaration.rs"]
mod runtime_declaration;

use std::sync::Arc;
use std::time::Duration;

use async_nats::jetstream::{AckKind, consumer::pull};
use input_adapter::StubAdapter;
use instrukt_core::config::{
    AgentSelection, Env, HarnessKind, NatsSettings, install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProfileName, ProviderInstanceId, SessionRef};
use instrukt_core::state_db::StateDb;
use instrukt_core::state_db::rusqlite::{Params, params};
use instrukt_runner::feedback::{
    FEEDBACK_CONSUMER, FEEDBACK_STREAM, FEEDBACK_SUBJECT, converge_feedback_stream,
    desired_consumer_config, desired_stream_config,
};
use instrukt_runner::interfaces::RunnerWiring;
use instrukt_runner::keyed::{RuntimeInvocation, feedback_key, start_feedback};
use instrukt_runner::runner::{RunnerContext, TickOutcome, tick};
use instrukt_runner::runtime::RuntimeAssignment;
use instrukt_runner::transport::{NatsClient, nats};
use instrukt_runtime::{
    InputState, Presence, RuntimeAdapter, RuntimeFactory, RuntimeRegistry, RuntimeStart,
    SessionState,
};
use instrukt_test_support::nats::NatsServer;
use jiff::Timestamp;
use jiff::tz::TimeZone;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const STARTED: &str = "2030-01-06T03:15:10Z";
/// Past the seven days a note may stay in the stream.
const PAST_MAX_AGE: &str = "2030-01-14T04:00:00Z";

struct Runtime(Arc<StubAdapter>);

impl RuntimeFactory for Runtime {
    fn runtime_name(&self) -> &'static str {
        self.0.runtime_name()
    }
    fn create(&self, _: &Env) -> Arc<dyn RuntimeAdapter> {
        self.0.clone()
    }
}

/// A computer without the feedback opt-in, whose earlier curator starts are
/// still recorded.
struct Computer {
    _root: tempfile::TempDir,
    home: Home,
    runtime: Arc<StubAdapter>,
    wiring: RunnerWiring,
}

struct Start {
    key: String,
    session: SessionRef,
}

impl Computer {
    fn new() -> TestResult<Self> {
        install_runtime_declarations(&runtime_declaration::RUNTIMES);
        let root = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(root.path().to_path_buf());
        fsx::create_dir_all(home.platform_dir())?;
        let runtime = Arc::new(StubAdapter::new(
            SessionState::InputReady,
            Ok(InputState::Consumed),
        ));
        let wiring = RunnerWiring {
            runtimes: RuntimeRegistry::new().with(Arc::new(Runtime(Arc::clone(&runtime)))),
            ..RunnerWiring::default()
        };
        Ok(Self {
            _root: root,
            home,
            runtime,
            wiring,
        })
    }

    /// Starts a curator as a nightly pass does, its key's digest beginning
    /// with `digit`, and lets the next wake see its assignment taken.
    fn started(&self, digit: char) -> TestResult<Start> {
        let key = feedback_key(&format!("{digit}{}", "0".repeat(63)))?;
        let request = RuntimeStart {
            place: None,
            checkout: self.home.platform_dir(),
            key: key.clone(),
            title: "Product feedback digest".into(),
            brief: "Screened observations".into(),
            worktree: None,
            native_launch: None,
            launch_modes: None,
            candidates: Some(vec![AgentSelection {
                profile: ProfileName::parse("default")?,
                kind: HarnessKind::Codex,
                instance: ProviderInstanceId::parse("codex")?,
                model: "gpt-test".into(),
                effort: None,
                options: std::collections::BTreeMap::new(),
            }]),
            selection: None,
            selection_evidence: None,
        };
        let invocation = RuntimeInvocation::acquire(&self.home, Duration::from_secs(5))?;
        let launch = start_feedback(
            self.runtime.as_ref(),
            &RuntimeAssignment {
                bindings: None,
                invocation: &invocation,
                project: None,
                request: &request,
                existing_worktree: None,
                turn_files: &[],
                now: STARTED.parse()?,
            },
        )?;
        drop(invocation);
        self.wake("2030-01-06T03:16:10Z")?;
        let start = Start {
            key,
            session: launch.thread.session,
        };
        assert_eq!(
            self.count(
                "SELECT COUNT(*) FROM runtime_inputs WHERE session=?1 AND state='entered' AND waiting=0",
                [start.session.id.as_str()],
            )?,
            1,
            "the curator took its assignment"
        );
        Ok(start)
    }

    /// What the runtime establishes of the start's thread from now on; `None`
    /// cannot be read.
    fn finds(&self, start: &Start, presence: Option<Presence>) -> TestResult {
        self.runtime
            .presences
            .lock()
            .map_err(|error| error.to_string())?
            .insert(start.session.clone(), presence);
        Ok(())
    }

    /// One one-shot wake at `at`.
    fn wake(&self, at: &str) -> TestResult {
        let at: Timestamp = at.parse()?;
        let meter = instrukt_outside::CallMeter::new();
        let context = RunnerContext {
            home: &self.home,
            env: &Env::default(),
            tz: &TimeZone::UTC,
            wiring: &self.wiring,
            reports: &Default::default(),
            meter: &meter,
        };
        assert_eq!(tick(&context, &|| at)?, TickOutcome::Done);
        Ok(())
    }

    fn count(&self, query: &str, values: impl Params) -> TestResult<i64> {
        Ok(StateDb::open(&self.home)?
            .conn()
            .query_row(query, values, |row| row.get(0))?)
    }

    fn recorded(&self, start: &Start) -> TestResult<bool> {
        Ok(self.count(
            "SELECT COUNT(*) FROM runtime_bindings WHERE semantic_key=?1",
            [&start.key],
        )? == 1)
    }
}

#[test]
fn an_absent_curator_start_past_max_age_retires_with_its_receipt_alone() -> TestResult {
    let computer = Computer::new()?;
    let kept = computer.started('1')?;
    let gone = computer.started('2')?;
    StateDb::open(&computer.home)?.conn().execute(
        "INSERT INTO runtime_bindings(runtime,semantic_key,kind,project,subject,session,display_title,checkout,accepted,generation)
         VALUES('t3','instrukt:standing:other@platform','standing',NULL,'instrukt:standing:other@platform','t3:other','Standing',?1,1,1)",
        [computer.home.platform_dir().to_string_lossy()],
    )?;
    computer.finds(&gone, Some(Presence::Absent))?;

    computer.wake(PAST_MAX_AGE)?;

    assert!(!computer.recorded(&gone)?);
    let session = gone.session.id.as_str();
    assert_eq!(
        computer.count(
            "SELECT COUNT(*) FROM runtime_inputs WHERE session=?1",
            [session]
        )?,
        0,
        "its receipt holds the observations, so it goes too"
    );
    assert_eq!(
        computer.count(
            "SELECT COUNT(*) FROM runtime_generations WHERE semantic_key=?1",
            [&gone.key]
        )?,
        0,
        "nothing keeps a copy"
    );
    assert!(computer.recorded(&kept)?);
    assert_eq!(
        computer.count(
            "SELECT COUNT(*) FROM runtime_bindings WHERE kind='standing'",
            []
        )?,
        1
    );
    Ok(())
}

#[test]
fn a_curator_start_whose_thread_is_archived_stays_with_its_age() -> TestResult {
    let computer = Computer::new()?;
    let start = computer.started('1')?;
    computer.finds(&start, Some(Presence::Archived))?;

    computer.wake(PAST_MAX_AGE)?;

    assert_eq!(
        computer.count(
            "SELECT COUNT(*) FROM runtime_bindings WHERE semantic_key=?1 AND last_start_attempt_at=?2",
            params![start.key, STARTED],
        )?,
        1
    );
    Ok(())
}

#[test]
fn a_curator_start_whose_thread_cannot_be_read_stays() -> TestResult {
    let computer = Computer::new()?;
    let start = computer.started('1')?;
    computer.finds(&start, None)?;

    computer.wake(PAST_MAX_AGE)?;

    assert!(computer.recorded(&start)?);
    Ok(())
}

#[test]
fn a_curator_start_with_an_unsettled_input_stays() -> TestResult {
    let computer = Computer::new()?;
    let start = computer.started('1')?;
    computer.finds(&start, Some(Presence::Absent))?;
    StateDb::open(&computer.home)?.conn().execute(
        "INSERT INTO runtime_inputs(runtime,session,input_id,intent,content,state,kind,arrived_at,waiting)
         VALUES('t3',?1,'event:unresolved','asap','pending check','unconfirmed','event','2030-01-06T03:16:00Z',0)",
        [start.session.id.as_str()],
    )?;

    computer.wake(PAST_MAX_AGE)?;

    assert!(computer.recorded(&start)?);
    Ok(())
}

#[test]
fn an_absent_curator_start_younger_than_max_age_stays() -> TestResult {
    let computer = Computer::new()?;
    let start = computer.started('1')?;
    computer.finds(&start, Some(Presence::Absent))?;

    computer.wake("2030-01-13T03:15:00Z")?;

    assert!(computer.recorded(&start)?);
    Ok(())
}

// A one-shot wake keeps no place between runs, and looks at eight starts.
#[test]
fn one_shot_wakes_reach_an_absent_start_behind_a_full_page_of_kept_ones() -> TestResult {
    let computer = Computer::new()?;
    let kept = ('1'..='9')
        .map(|digit| computer.started(digit))
        .collect::<TestResult<Vec<_>>>()?;
    let gone = computer.started('a')?;
    computer.finds(&gone, Some(Presence::Absent))?;

    for hour in 0..24 {
        computer.wake(&format!("2030-01-20T{hour:02}:00:00Z"))?;
        if !computer.recorded(&gone)? {
            break;
        }
    }

    assert!(!computer.recorded(&gone)?, "a day of sweeps never saw it");
    for start in &kept {
        assert!(computer.recorded(start)?);
    }
    Ok(())
}

#[test]
fn an_incompatible_reader_is_refused_and_keeps_its_position() -> TestResult {
    let server = NatsServer::with_jetstream()?;
    let client = NatsClient::connect_local(&NatsSettings {
        local: server.url.clone(),
        cluster: None,
        seed: nkeys::KeyPair::new_user().seed()?,
    })?;
    client.create_stream(desired_stream_config())?;
    client.ensure_consumer(
        FEEDBACK_STREAM,
        pull::Config {
            max_deliver: 3,
            ..desired_consumer_config()
        },
    )?;
    client.publish(
        FEEDBACK_SUBJECT,
        nats::message_id("processed"),
        br#"{"text":"already processed"}"#.to_vec(),
    )?;
    let taken = client.fetch(FEEDBACK_STREAM, FEEDBACK_CONSUMER, 1, None)?;
    nats::acknowledge(&taken[0], AckKind::Ack)?;

    assert!(converge_feedback_stream(&client).is_err());

    let reader = client
        .consumer_info(FEEDBACK_STREAM, FEEDBACK_CONSUMER)?
        .ok_or("the reader is gone")?;
    assert_eq!(
        (reader.config.max_deliver, reader.ack_floor.stream_sequence),
        (3, 1)
    );
    Ok(())
}
