//! What a running session's role moving to another choice does to that session,
//! through the runner's public wake with a real store and a recording runtime.
#[path = "support/input_adapter.rs"]
mod input_adapter;

#[path = "support/moving_session.rs"]
mod moving_session;

#[path = "support/runtime_declaration.rs"]
mod runtime_declaration;

use std::sync::Arc;

use instrukt_core::config::{
    COMPANY_SCHEMA_VERSION, Env, GLOBAL_SCHEMA_VERSION, install_runtime_declarations,
};
use instrukt_core::state_db::StateDb;
use instrukt_core::{fsx, home::Home, ids::SessionRef};
use instrukt_runner::agents::{AvailabilityStatus, availability};
use instrukt_runner::inputs::{Entry, InputKind, Intent, retain};
use instrukt_runner::interfaces::RunnerWiring;
use instrukt_runner::runner::{RunnerContext, TickOutcome, tick};
use instrukt_runner::state::{RunnerState, StateError};
use instrukt_runtime::RuntimeRegistry;
use instrukt_test_support::repo;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use moving_session::MovingSession;

const FIRST: &str = "{profile: codex, model: gpt-6.1-sol}";
const OTHER: &str = "{profile: claude, model: claude-opus-5-5}";
const LAST: &str = "{profile: claude, model: claude-sonnet-5-6}";

/// The session `t3:worker` of the role `responder`, at work on [`FIRST`].
struct Worker {
    _root: tempfile::TempDir,
    home: Home,
    session: Arc<MovingSession>,
    now: Timestamp,
}

impl Worker {
    fn at_work() -> anyhow::Result<Self> {
        install_runtime_declarations(&runtime_declaration::RUNTIMES);
        let root = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(root.path().to_path_buf());
        fsx::create_dir_all(home.root())?;
        Ok(Self {
            _root: root,
            home,
            session: Arc::new(MovingSession::at_work("codex", "gpt-6.1-sol")),
            now: "2026-11-06T10:05:00Z".parse()?,
        })
    }

    /// The role's choices are `choices` now, and the session, held in `home`,
    /// is to follow: what the runner retains when it reads of that change.
    fn moves_to(&self, id: &str, home: &str, choices: &[&str]) -> anyhow::Result<()> {
        fsx::write(
            self.home.agents_file(),
            format!(
                "schema_version: 5\nroles: {{responder: {{candidates: [{}]}}}}\n",
                choices.join(", ")
            ),
        )?;
        let change = serde_json::json!({"role": "responder", "home": home, "responsibility": null});
        self.retain(id, InputKind::Selection, &change.to_string())
    }

    fn retain(&self, id: &str, kind: InputKind, content: &str) -> anyhow::Result<()> {
        let entry = Entry {
            id,
            kind,
            assignment: None,
            source_at: None,
            arrived_at: self.now,
            intent: Intent::Asap,
            content,
        };
        let target = SessionRef::parse("t3:worker")?;
        Ok(
            RunnerState::new(&self.home)
                .write::<_, StateError>(|tx| retain(tx, &target, &entry))?,
        )
    }

    /// The runner wakes up `minutes` later.
    fn wake(&mut self, minutes: i64) -> anyhow::Result<()> {
        self.now = self.now.checked_add(SignedDuration::from_mins(minutes))?;
        let wiring = RunnerWiring {
            runtimes: RuntimeRegistry::new()
                .with(Arc::new(moving_session::Runtime(self.session.clone()))),
            ..RunnerWiring::default()
        };
        let context = RunnerContext {
            home: &self.home,
            env: &Env::default(),
            tz: &TimeZone::UTC,
            wiring: &wiring,
            reports: &Default::default(),
            meter: &instrukt_outside::CallMeter::new(),
        };
        let now = self.now;
        assert_eq!(tick(&context, &|| now)?, TickOutcome::Done);
        Ok(())
    }

    /// The session's run ends on its account's quota, back in an hour.
    fn runs_out(&self) -> anyhow::Result<()> {
        let back = self.now.checked_add(SignedDuration::from_hours(1))?;
        self.session.run_out(self.now, back)
    }

    /// The state of each change the store still holds for the session.
    fn changes(&self) -> anyhow::Result<Vec<String>> {
        let db = StateDb::open(&self.home)?;
        let mut rows = db
            .conn()
            .prepare("SELECT state FROM runtime_inputs WHERE kind='selection' ORDER BY rowid")?;
        Ok(rows
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }
}

#[test]
fn a_newer_change_takes_the_place_of_one_still_waiting() -> anyhow::Result<()> {
    let mut worker = Worker::at_work()?;
    worker.moves_to("first", "platform", &[OTHER])?;
    worker.wake(1)?;
    // The runtime is asked once during a run, however often the runner looks.
    worker.wake(1)?;
    worker.moves_to("second", "platform", &[LAST])?;
    worker.wake(1)?;
    worker.session.finish()?;
    worker.wake(1)?;
    worker.wake(1)?;
    assert_eq!(
        worker.session.asked()?,
        [
            "claude-opus-5-5 refused",
            "claude-sonnet-5-6 refused",
            "claude-sonnet-5-6 set",
        ]
    );
    Ok(())
}

#[test]
fn a_change_the_session_can_never_take_is_asked_once_and_holds_up_no_later_one()
-> anyhow::Result<()> {
    let mut worker = Worker::at_work()?;
    worker.session.never_takes("claude-opus-5-5")?;
    worker.session.finish()?;
    worker.moves_to("never", "platform", &[OTHER])?;
    worker.wake(1)?;
    worker.wake(1)?;
    assert_eq!(worker.session.asked()?, ["claude-opus-5-5 refused"]);
    assert_eq!(worker.changes()?, ["set_aside"]);
    worker.moves_to("next", "platform", &[LAST])?;
    worker.wake(1)?;
    assert_eq!(
        worker.session.asked()?,
        ["claude-opus-5-5 refused", "claude-sonnet-5-6 set"]
    );
    Ok(())
}

#[test]
fn a_change_for_a_session_that_is_gone_is_dropped() -> anyhow::Result<()> {
    let mut worker = Worker::at_work()?;
    worker.moves_to("change", "platform", &[OTHER])?;
    worker.wake(1)?;
    worker.session.archive()?;
    worker.wake(1)?;
    assert!(worker.changes()?.is_empty());
    assert_eq!(worker.session.asked()?, ["claude-opus-5-5 refused"]);
    Ok(())
}

/// Without the running service nothing reports a quota end as it happens: the
/// next wake finds it, on every standing agent whose run ended.
#[test]
fn a_wake_finds_that_a_standing_agents_run_ended_on_its_quota() -> anyhow::Result<()> {
    let mut worker = Worker::at_work()?;
    fsx::write(
        worker.home.global_config(),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"),
    )?;
    StateDb::open(&worker.home)?.conn().execute(
        "INSERT INTO procedure_responsibilities
             (responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session)
         VALUES('respond','reactions/procedure/respond','platform',1,'respond',?1,'{\"role\":\"responder\"}','{}','t3:worker')",
        [worker.home.root().to_string_lossy()],
    )?;
    worker.wake(1)?;
    assert!(availability(&worker.home, worker.now)?.is_empty());
    worker.runs_out()?;
    worker.wake(1)?;
    let out: Vec<_> = availability(&worker.home, worker.now)?
        .into_iter()
        .map(|mark| (mark.profile.to_string(), mark.model, mark.status))
        .collect();
    assert_eq!(
        out,
        [(
            "codex".to_owned(),
            Some("gpt-6.1-sol".to_owned()),
            AvailabilityStatus::Unavailable
        )]
    );
    // What the runner reacts to names the session, so its work can go on.
    let told: u32 = StateDb::open(&worker.home)?.conn().query_row(
        "SELECT count(*) FROM events WHERE name='instrukt.agents.exhausted' AND instr(envelope,'t3:worker')>0",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(told, 1);
    Ok(())
}

#[test]
fn work_that_ran_out_again_goes_on_again_on_the_next_choice() -> anyhow::Result<()> {
    let mut worker = Worker::at_work()?;
    for id in ["first", "second"] {
        worker.runs_out()?;
        worker.moves_to(id, "platform", &[FIRST, OTHER, LAST])?;
        worker.wake(1)?;
    }
    assert_eq!(
        worker.session.asked()?,
        [
            "run 1 goes on with claude-opus-5-5",
            "run 2 goes on with claude-sonnet-5-6",
        ]
    );
    Ok(())
}

#[test]
fn with_no_choice_left_the_work_goes_on_before_what_was_sent_meanwhile() -> anyhow::Result<()> {
    let mut worker = Worker::at_work()?;
    worker.runs_out()?;
    worker.moves_to("change", "platform", &[FIRST])?;
    worker.wake(1)?;
    worker.retain("meanwhile", InputKind::Event, "{}")?;
    worker.wake(1)?;
    assert!(worker.session.asked()?.is_empty());
    worker.wake(60)?;
    assert_eq!(
        worker.session.asked()?,
        ["run 1 goes on with gpt-6.1-sol", "a message"]
    );
    Ok(())
}

#[test]
fn an_event_whose_continued_run_is_interrupted_is_handed_over_again() -> anyhow::Result<()> {
    let mut worker = Worker::at_work()?;
    worker.session.finish()?;
    worker.retain("event", InputKind::Event, "{}")?;
    // The event is handed over, then seen to have entered with run 2.
    worker.wake(1)?;
    worker.wake(1)?;
    worker.runs_out()?;
    worker.moves_to("change", "platform", &[FIRST, OTHER])?;
    worker.wake(1)?;
    worker.session.interrupt()?;
    worker.wake(1)?;
    assert_eq!(
        worker.session.asked()?,
        [
            "a message",
            "run 2 goes on with claude-opus-5-5",
            "a message",
        ]
    );
    Ok(())
}

#[test]
fn a_conversations_turn_that_ran_out_is_left_to_its_own_delivery() -> anyhow::Result<()> {
    let mut worker = Worker::at_work()?;
    // The runner reads a company's committed document alone.
    let company = worker.home.root().join("companies/acme");
    fsx::create_dir_all(&company)?;
    fsx::write(
        company.join("company.yaml"),
        format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n"),
    )?;
    repo::git(&company, ["init", "-q", "-b", "main"])?;
    repo::git(&company, ["add", "company.yaml"])?;
    repo::git(&company, ["commit", "-q", "-m", "init company"])?;
    worker.runs_out()?;
    worker.moves_to("change", "company:acme", &[OTHER])?;
    worker.wake(1)?;
    assert_eq!(worker.session.asked()?, ["claude-opus-5-5 set"]);
    Ok(())
}
