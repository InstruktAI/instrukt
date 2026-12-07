//! ASAP event delivery through the runner's public adapter boundary.
#[path = "support/input_adapter.rs"]
mod input_adapter;

use std::time::Duration;

use input_adapter::StubAdapter;
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_core::docs::{ValidationRequest, validate};
use instrukt_core::interfaces::CoreWiring;
use instrukt_core::{fsx, home::Home, ids::SessionRef};
use instrukt_runner::inputs::{Entry, InputKind, InputOutcome, Intent, enqueue};
use instrukt_runner::keyed::RuntimeInvocation;
use instrukt_runtime::{DeliveryRealization, InputState, RuntimeAdapter, SessionState};

// spec: project/instrukt/spec/feature/runner/procedure-event-delivery UC-PED3
#[test]
fn asap_hands_over_at_the_first_opportunity_the_runtime_provides() -> anyhow::Result<()> {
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
    let invocation = RuntimeInvocation::acquire(&home, Duration::from_secs(5))?;
    for (capability, session) in [
        (DeliveryRealization::Steering, "steering"),
        (DeliveryRealization::Queued, "queued"),
        (DeliveryRealization::EntryOnly, "entry"),
    ] {
        let target = SessionRef::parse(&format!("t3:{session}"))?;
        let mut adapter = StubAdapter::new(SessionState::Running, Ok(InputState::Accepted));
        adapter.realization = capability;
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
        let outcome = enqueue(&invocation, &adapter, None, &target, &event)?;
        assert_eq!(adapter.read_state(&target)?.state(), SessionState::Running);
        if capability == DeliveryRealization::EntryOnly {
            assert_eq!(outcome, InputOutcome::Pending);
            let next = Entry {
                id: next_id,
                content: r#"{"id":"second"}"#,
                ..event
            };
            assert_eq!(
                enqueue(&invocation, &adapter, None, &target, &next)?,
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
            assert_eq!(
                enqueue(&invocation, &adapter, None, &target, &next)?,
                InputOutcome::Accepted
            );
        } else {
            assert_eq!(outcome, InputOutcome::Accepted);
        }
        let sent = adapter
            .sent
            .lock()
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        assert_eq!(sent.len(), 1);
        let entries: Vec<_> = sent[0]
            .lines()
            .filter_map(|line| line.strip_prefix("Entry: "))
            .collect();
        if capability == DeliveryRealization::EntryOnly {
            assert_eq!(entries, [event.id, next_id]);
        } else {
            assert_eq!(entries, [event.id]);
        }
    }
    Ok(())
}
