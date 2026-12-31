//! Event delivery through the runner's public boundary, with a real store and a
//! recording runtime.
#[path = "support/input_adapter.rs"]
mod input_adapter;

#[path = "support/operator_status.rs"]
mod operator_status;

#[path = "support/runtime_declaration.rs"]
mod runtime_declaration;

use std::sync::Arc;
use std::time::Duration;

use input_adapter::StubAdapter;
use instrukt_core::config::{
    Env, GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION, install_runtime_declarations,
};
use instrukt_core::docs::{ValidationRequest, validate};
use instrukt_core::interfaces::CoreWiring;
use instrukt_core::state_db::StateDb;
use instrukt_core::{
    fsx,
    home::Home,
    ids::{InputId, RunId, SessionRef},
};
use instrukt_runner::github_mention::{
    MentionPayload, TurnProvenance, active_turn_provenance, input_id,
};
use instrukt_runner::inputs::{Entry, InputKind, InputOutcome, Intent, enqueue};
use instrukt_runner::interfaces::RunnerWiring;
use instrukt_runner::keyed::RuntimeInvocation;
use instrukt_runner::runner::{RunnerContext, TickOutcome, tick};
use instrukt_runner::state::RunnerState;
use instrukt_runtime::{
    ActiveTurn, DeliveryRealization, InputState, OpeningInput, RuntimeAdapter, SessionState,
};
use instrukt_runtime::{RuntimeFactory, RuntimeRegistry};
use jiff::tz::TimeZone;

struct RecordingRuntime(Arc<StubAdapter>);

impl RuntimeFactory for RecordingRuntime {
    fn runtime_name(&self) -> &'static str {
        self.0.runtime_name()
    }
    fn create(&self, _: &Env) -> Arc<dyn RuntimeAdapter> {
        self.0.clone()
    }
}

// spec: project/instrukt/spec/feature/runner/procedure-event-delivery UC-PED3
#[test]
fn asap_hands_over_at_the_first_opportunity_the_runtime_provides() -> anyhow::Result<()> {
    install_runtime_declarations(&runtime_declaration::RUNTIMES);
    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().join("home"));
    let project = root.path().join("demo");
    let procedures = project.join("docs/domain/reactions/procedure");
    fsx::create_dir_all(&procedures)?;
    fsx::write(
        project.join("instrukt.yaml"),
        format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\n"),
    )?;
    fsx::write(
        procedures.join("record.md"),
        "---\ndescription: Record an update.\nsubscriptions: [example.changed]\nsubscription_home: project\ninterruptible: true\n---\n\n# Record — Procedure\n\n## Goal\n\nRecord the supplied update.\n\n## Preconditions\n\nAn update arrived.\n\n## Steps\n\nRead the update.\n\n## Outputs\n\nA recorded update.\n\n## Recovery\n\nReport read failures.\n",
    )?;
    let validation = validate(&ValidationRequest {
        home: &home,
        repo_root: &project,
        paths: &[],
        wiring: &CoreWiring::default(),
    })?;
    assert!(validation.findings.is_empty(), "{:?}", validation.findings);
    for (capability, session) in [
        (DeliveryRealization::EntryOnly, "entry"),
        (DeliveryRealization::Steering, "steering"),
        (DeliveryRealization::Queued, "queued"),
    ] {
        let home = Home::at_user_home(root.path().join(session));
        let invocation = RuntimeInvocation::acquire(&home, Duration::from_secs(5))?;
        let target = SessionRef::parse("t3:working")?;
        let mut adapter = StubAdapter::new(SessionState::Running, Ok(InputState::Accepted));
        adapter.realization = capability;
        let adapter = Arc::new(adapter);
        let event = Entry {
            id: "first",
            kind: InputKind::Event,
            assignment: None,
            source_at: None,
            arrived_at: "2030-01-01T10:00:00Z".parse()?,
            intent: Intent::Asap,
            content: r#"{"id":"first"}"#,
        };
        let next_id = "second";
        let outcome = enqueue(&invocation, adapter.as_ref(), None, &target, &event)?;
        assert_eq!(adapter.read_state(&target)?.state(), SessionState::Running);
        if capability == DeliveryRealization::EntryOnly {
            assert_eq!(outcome, InputOutcome::Pending);
            let next = Entry {
                id: next_id,
                content: r#"{"id":"second"}"#,
                ..event
            };
            assert_eq!(
                enqueue(&invocation, adapter.as_ref(), None, &target, &next)?,
                InputOutcome::Pending
            );
            assert!(
                adapter
                    .sent
                    .lock()
                    .map_err(|error| anyhow::anyhow!("{error}"))?
                    .is_empty()
            );
            *adapter
                .state
                .lock()
                .map_err(|error| anyhow::anyhow!("{error}"))? = SessionState::InputReady;
            let wiring = RunnerWiring {
                runtimes: RuntimeRegistry::new().with(Arc::new(RecordingRuntime(adapter.clone()))),
                ..RunnerWiring::default()
            };
            let meter = instrukt_outside::CallMeter::new();
            let context = RunnerContext {
                home: &home,
                env: &Env::default(),
                tz: &TimeZone::UTC,
                wiring: &wiring,
                reports: &Default::default(),
                meter: &meter,
            };
            assert_eq!(tick(&context, &|| event.arrived_at)?, TickOutcome::Done);
        } else {
            assert_eq!(outcome, InputOutcome::Accepted);
        }
        let sent = adapter
            .sent
            .lock()
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        assert_eq!(sent.len(), 1);
        let snapshot = match capability {
            DeliveryRealization::EntryOnly => "asap-combined-at-entry",
            DeliveryRealization::Steering | DeliveryRealization::Queued => "asap-while-running",
        };
        insta::assert_snapshot!(snapshot, sent[0].as_str());
    }
    Ok(())
}

/// One agent `t3:working` whose runtime takes messages for its next turn.
struct Agent {
    _root: tempfile::TempDir,
    invocation: RuntimeInvocation,
    adapter: StubAdapter,
}

impl Agent {
    fn new(state: SessionState) -> anyhow::Result<Self> {
        let root = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(root.path().to_path_buf());
        Ok(Self {
            invocation: RuntimeInvocation::acquire(&home, Duration::from_secs(5))?,
            adapter: StubAdapter::new(state, Ok(InputState::Accepted)),
            _root: root,
        })
    }

    /// Hands the agent the event `id`, or takes its delivery up again.
    fn deliver(&self, id: &str, intent: Intent) -> anyhow::Result<InputOutcome> {
        let event = Entry {
            id,
            kind: InputKind::Event,
            assignment: None,
            source_at: None,
            arrived_at: "2030-01-01T10:00:00Z".parse()?,
            intent,
            content: "{}",
        };
        let target = SessionRef::parse("t3:working")?;
        Ok(enqueue(
            &self.invocation,
            &self.adapter,
            None,
            &target,
            &event,
        )?)
    }

    fn messages(&self) -> anyhow::Result<usize> {
        let sent = self.adapter.sent.lock();
        Ok(sent.map_err(|error| anyhow::anyhow!("{error}"))?.len())
    }
}

fn set<T>(value: &std::sync::Mutex<T>, to: T) -> anyhow::Result<()> {
    *value.lock().map_err(|error| anyhow::anyhow!("{error}"))? = to;
    Ok(())
}

#[test]
fn an_agent_waiting_on_background_work_receives_an_interrupting_event() -> anyhow::Result<()> {
    let agent = Agent::new(SessionState::Waiting)?;
    assert_eq!(agent.deliver("next", Intent::Asap)?, InputOutcome::Accepted);
    assert_eq!(agent.messages()?, 1);
    Ok(())
}

#[test]
fn an_agent_waiting_on_background_work_is_left_alone_until_it_is_idle() -> anyhow::Result<()> {
    let agent = Agent::new(SessionState::Waiting)?;
    assert_eq!(agent.deliver("next", Intent::Entry)?, InputOutcome::Pending);
    assert_eq!(agent.messages()?, 0);
    set(&agent.adapter.state, SessionState::InputReady)?;
    assert_eq!(
        agent.deliver("next", Intent::Entry)?,
        InputOutcome::Accepted
    );
    assert_eq!(agent.messages()?, 1);
    Ok(())
}

#[test]
fn an_interrupting_event_is_handed_over_though_a_run_began_after_the_idle_look()
-> anyhow::Result<()> {
    let agent = Agent::new(SessionState::InputReady)?;
    set(&agent.adapter.after_first_read, Some(SessionState::Running))?;
    assert_eq!(agent.deliver("next", Intent::Asap)?, InputOutcome::Accepted);
    assert_eq!(agent.messages()?, 1);
    Ok(())
}

#[test]
fn a_message_whose_acknowledgement_was_lost_is_found_waiting_and_not_sent_again()
-> anyhow::Result<()> {
    let agent = Agent::new(SessionState::Running)?;
    set(&agent.adapter.lose_next_acknowledgement, true)?;
    assert!(agent.deliver("next", Intent::Asap).is_err());
    assert_eq!(agent.deliver("next", Intent::Asap)?, InputOutcome::Accepted);
    assert_eq!(agent.messages()?, 1);
    Ok(())
}

#[test]
fn entries_set_aside_are_listed_briefly_and_retired_after_their_retention() -> anyhow::Result<()> {
    install_runtime_declarations(&runtime_declaration::RUNTIMES);
    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().to_path_buf());
    fsx::atomic_write(
        &home.global_config(),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n").as_bytes(),
    )?;
    let digest = format!("sha256:{}", "a".repeat(64));
    let db = StateDb::open(&home)?;
    for n in 0..12 {
        db.conn().execute(
            "INSERT INTO runtime_inputs(runtime,session,input_id,intent,content,state,kind,arrived_at,failure)
             VALUES('t3','test',?1,'asap',?2,'set_aside','event','2026-11-05T00:00:00Z','too big')",
            [&format!("retained-{n}"), &digest],
        )?;
    }
    // The runner stopped after compacting an approval's input and before the
    // approval recorded its own ending.
    db.conn().execute(
        "UPDATE runtime_inputs SET kind='approval' WHERE input_id='retained-0'",
        [],
    )?;
    db.conn().execute(
        "INSERT INTO approval_attention(todo_id,decision_sequence,content,target,input_id,state)
         VALUES('interrupted-approval',1,?1,'t3:test','retained-0','pending')",
        ["x".repeat(71_757)],
    )?;
    db.conn().execute_batch(
        "CREATE TRIGGER require_approval_settlement BEFORE DELETE ON approval_attention
         WHEN OLD.state!='set_aside' OR length(OLD.content)!=71
         BEGIN SELECT RAISE(ABORT, 'approval must settle and compact before retirement'); END;",
    )?;
    drop(db);
    let listed_at = "2026-11-06T00:00:00Z".parse()?;
    let listed = operator_status::operator_status(&home, root.path(), listed_at)?;
    assert_eq!(listed["set_aside"]["count"], 12);
    assert_eq!(
        listed["set_aside"]["recent"].as_array().map(Vec::len),
        Some(10)
    );

    let adapter = StubAdapter::new(SessionState::Running, Ok(InputState::Accepted));
    let wiring = RunnerWiring {
        runtimes: RuntimeRegistry::new().with(Arc::new(RecordingRuntime(Arc::new(adapter)))),
        ..RunnerWiring::default()
    };
    let context = RunnerContext {
        home: &home,
        env: &Env::default(),
        tz: &TimeZone::UTC,
        wiring: &wiring,
        reports: &Default::default(),
        meter: &instrukt_outside::CallMeter::new(),
    };
    let long_after: jiff::Timestamp = "2090-01-01T00:00:00Z".parse()?;
    assert_eq!(tick(&context, &|| long_after)?, TickOutcome::Done);
    let retired = operator_status::operator_status(&home, root.path(), long_after)?;
    assert_eq!(retired["set_aside"]["count"], 0);
    let approvals: u32 = StateDb::open(&home)?.conn().query_row(
        "SELECT count(*) FROM approval_attention",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(approvals, 0);
    Ok(())
}

/// A session that took a GitHub mention, handed over under the command
/// `mention-1`.
fn session_with_a_mention(home: &Home) -> anyhow::Result<SessionRef> {
    let mention = MentionPayload {
        project: "demo".into(),
        todo_id: "todo-1".into(),
        todo_slug: "demo-todo".into(),
        target_label: "issue #7".into(),
        comment_key: "issue-comment:1".into(),
        comment_url: "https://github.test/acme/demo/issues/7#issuecomment-1".into(),
        author_login: "alice".into(),
        writers: vec!["alice".into()],
        owners_only: true,
        comment_created_at: "2030-01-01T09:00:00Z".into(),
        stripped_body: "@instruktai-author looks good".into(),
        context: None,
    };
    StateDb::open(home)?.conn().execute(
        "INSERT INTO runtime_inputs(runtime,session,input_id,kind,assignment,intent,content,state,
                                    arrived_at,accepted_at,dispatch_command_id)
         VALUES('t3','working',?1,'github_mention',?2,'asap',?3,'accepted',
                '2030-01-01T09:00:00Z','2030-01-01T09:00:00Z','mention-1')",
        [
            input_id(&mention.todo_id, &mention.comment_key),
            serde_json::to_string(&mention.assignment())?,
            serde_json::to_string(&mention)?,
        ],
    )?;
    Ok(SessionRef::parse("t3:working")?)
}

/// What a person may approve in a turn depends on who began its work, also
/// after that work went on in a turn the runtime opened itself.
#[test]
fn a_turn_that_continues_the_work_of_a_mention_is_a_mention_turn() -> anyhow::Result<()> {
    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().to_path_buf());
    let session = session_with_a_mention(&home)?;
    let adapter = StubAdapter::new(SessionState::Running, Ok(InputState::Accepted));
    let provenance_of = |continues: Option<&str>| -> anyhow::Result<TurnProvenance> {
        *adapter.active.lock().map_err(|e| anyhow::anyhow!("{e}"))? = Some(ActiveTurn {
            run_id: RunId::parse("run-2")?,
            input_id: Some(InputId::parse("opened-by-the-runtime")?),
            continues: continues.map(InputId::parse).transpose()?,
            started_at: "2030-01-01T09:05:00Z".parse()?,
            opening_input: OpeningInput::Unavailable,
            typed: Vec::new(),
        });
        Ok(active_turn_provenance(
            &RunnerState::new(&home),
            &adapter,
            &session,
        )?)
    };
    let TurnProvenance::ActiveGitHubMention(mention) = provenance_of(Some("mention-1"))? else {
        anyhow::bail!("the continued turn is no mention turn");
    };
    assert_eq!(mention.comment_key, "issue-comment:1");
    assert_eq!(provenance_of(None)?, TurnProvenance::NotGitHubMention);
    Ok(())
}

/// While the runtime cannot say what a session is doing, a mention it took, or
/// one whose hand-over is unconfirmed, may be what it works on: no approval is
/// recorded as a person's then.
#[test]
fn a_session_that_cannot_be_read_may_still_be_in_its_mentions_turn() -> anyhow::Result<()> {
    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().to_path_buf());
    let session = session_with_a_mention(&home)?;
    let adapter = StubAdapter::new(SessionState::Running, Ok(InputState::Accepted));
    adapter
        .presences
        .lock()
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .insert(session.clone(), None);
    let state = RunnerState::new(&home);
    let taken = active_turn_provenance(&state, &adapter, &session)?;
    StateDb::open(&home)?.conn().execute(
        "UPDATE runtime_inputs SET state='selected',waiting=1,accepted_at=NULL",
        [],
    )?;
    let unconfirmed = active_turn_provenance(&state, &adapter, &session)?;
    for provenance in [taken, unconfirmed] {
        assert!(
            matches!(provenance, TurnProvenance::UnobservableGitHubMention { .. }),
            "{provenance:?}"
        );
    }
    Ok(())
}
