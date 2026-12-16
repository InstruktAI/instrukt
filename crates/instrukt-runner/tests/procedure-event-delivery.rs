//! ASAP event delivery through the runner's public adapter boundary.
#[path = "support/input_adapter.rs"]
mod input_adapter;

#[path = "support/runtime_declaration.rs"]
mod runtime_declaration;

use std::sync::Arc;
use std::time::Duration;

use input_adapter::StubAdapter;
use instrukt_core::config::{Env, PROJECT_SCHEMA_VERSION, install_runtime_declarations};
use instrukt_core::docs::{ValidationRequest, validate};
use instrukt_core::interfaces::CoreWiring;
use instrukt_core::{fsx, home::Home, ids::SessionRef};
use instrukt_runner::inputs::{Entry, InputKind, InputOutcome, Intent, enqueue};
use instrukt_runner::interfaces::RunnerWiring;
use instrukt_runner::keyed::RuntimeInvocation;
use instrukt_runner::runner::{RunnerContext, TickOutcome, tick};
use instrukt_runtime::{DeliveryRealization, InputState, RuntimeAdapter, SessionState};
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
