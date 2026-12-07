//! Standing-agent acceptance at the isolated CLI and runtime boundaries.

use crate::fixtures::conversing::{Running, wait};
use crate::procedure_event_delivery::Responsibility;

// spec: project/instrukt/spec/feature/runner/procedure-standing-agent UC-PSA1
#[test]
fn first_matching_event_is_retained_before_the_project_agent_starts()
-> Result<(), Box<dyn std::error::Error>> {
    let r = Responsibility::new("");
    assert!(r.runtime.threads().is_empty());
    r.runtime.flag("hold-start", true);
    r.append("first");
    let mut tick = Running::spawn(
        r.computer
            .env
            .instrukt_process(&r.computer.env.path(""))
            .arg("tick"),
    );
    wait("the first agent's held start", || r.runtime.start_held());

    // Read through a separate connection while the fake host has not yet
    // created the thread: the retained envelope must already be committed.
    let retained: Result<String, _> = r
        .computer
        .db()
        .query_row(
            "SELECT envelope FROM procedure_activations WHERE event_id=?1 AND procedure=?2 AND exact_home=?3",
            ["first", "reactions/procedure/respond", "project:fork"],
            |row| row.get(0),
        );
    let no_agent_yet = r.runtime.threads().is_empty();
    r.runtime.flag("hold-start", false);
    wait("the first event's tick to finish", || {
        tick.exited().is_some()
    });
    assert!(tick.exited().is_some_and(|status| status.success()));
    let envelope: serde_json::Value = serde_json::from_str(&retained?)?;
    assert_eq!(envelope["id"], "first");
    assert_eq!(envelope["type"], "example.changed");
    assert_eq!(envelope["home"], "project:fork");
    assert!(no_agent_yet);
    assert_eq!(r.runtime.threads().len(), 1);
    assert_eq!(
        r.runtime.folder("s1").canonicalize()?,
        r.computer.project.path().canonicalize()?
    );
    let input = r.runtime.input_log("s1");
    assert!(input.contains("[Instrukt Assignment]"));
    assert!(input.contains("Procedure: reactions/procedure/respond\n"));
    assert!(input.contains("Role: responder\n"));
    assert!(input.contains("Home: project:fork\n"));
    assert!(input.contains("Entry: event:first:reactions/procedure/respond:project:fork"));
    Ok(())
}
