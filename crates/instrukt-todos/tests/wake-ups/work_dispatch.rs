//! Which model a picked-up todo starts on, and what a start that did not
//! succeed leaves behind: the runner's wake-up over the real work record
//! (`project/instrukt/spec/feature/runner/work-dispatch`).

use crate::computer::{BadStart, Computer, at};
use instrukt_core::config::HarnessKind;
use instrukt_core::ids::{ProfileName, ProviderInstanceId};
use instrukt_runner::agents::{Availability, AvailabilityStatus, mark_availability};
use instrukt_runner::interfaces::TodoKind;
use instrukt_runtime::{ProviderFacts, ProviderSnapshot, ReportedModel, SessionState, UsageWindow};

const SOL: (&str, &str) = ("codex", "gpt-6.1-sol");
const OPUS_THEN_SOL: [(&str, &str); 2] = [("claude", "claude-opus-5-5"), SOL];

fn picked_up() -> Computer {
    Computer::new("enabled: true")
}

fn change(computer: &Computer, name: &str) {
    computer.create(name, TodoKind::Change, None, &[]);
}

/// The models of the conversations started so far, in order.
fn models(computer: &Computer) -> Vec<String> {
    let started = computer.runtime.started();
    let selections = started.into_iter().filter_map(|(_, start)| start.selection);
    selections.map(|selection| selection.model).collect()
}

/// A runtime that has both models, the first one's account at a full usage
/// window without a reset.
fn first_account_full() -> ProviderSnapshot {
    let provider = |instance: &str, kind, model: &str, usage| ProviderFacts {
        instance: ProviderInstanceId::parse(instance).unwrap(),
        kind: Some(kind),
        unavailable_reason: None,
        models: vec![ReportedModel {
            name: model.into(),
            aliases: Vec::new(),
        }],
        usage,
    };
    let full = UsageWindow {
        id: "session".into(),
        used_percent: 100.0,
        resets_at: None,
        model_family: None,
    };
    ProviderSnapshot {
        native_picks: Default::default(),
        providers: vec![
            provider(
                "claudeAgent",
                HarnessKind::Claude,
                "claude-opus-5-5",
                vec![full],
            ),
            provider("codex", HarnessKind::Codex, "gpt-6.1-sol", Vec::new()),
        ],
    }
}

#[test]
fn a_usage_report_read_again_does_not_lengthen_the_restriction_it_gave() {
    let computer = picked_up();
    computer.set_models(&OPUS_THEN_SOL);
    computer.runtime.report(first_account_full());
    // The only wake-up that gets a report.
    computer.wake("2030-01-06T08:00:00Z");

    change(&computer, "within-the-hour");
    computer.wake("2030-01-06T08:30:00Z");
    change(&computer, "after-the-hour");
    computer.wake("2030-01-06T09:01:00Z");

    assert_eq!(models(&computer), ["gpt-6.1-sol", "claude-opus-5-5"]);
}

#[test]
fn a_start_without_an_answer_is_tried_again_with_its_own_choice() {
    let computer = picked_up();
    computer.set_models(&OPUS_THEN_SOL);
    change(&computer, "tidy-imports");
    computer.runtime.fail_next_start(BadStart::Unanswered);
    computer.wake("2030-01-06T08:00:00Z");
    assert!(computer.runtime.started().is_empty());
    mark(&computer, "claude", AvailabilityStatus::Unavailable);

    computer.wake("2030-01-06T08:01:00Z");

    assert_eq!(models(&computer), ["claude-opus-5-5"]);
}

#[test]
fn a_start_the_runtime_refused_is_tried_again() {
    let computer = picked_up();
    change(&computer, "tidy-imports");
    computer.runtime.fail_next_start(BadStart::Refused);
    computer.wake("2030-01-06T08:00:00Z");
    assert!(computer.runtime.started().is_empty());

    computer.wake("2030-01-06T08:01:00Z");

    assert_eq!(computer.runtime.started().len(), 1);
}

#[test]
fn work_waits_unclaimed_while_no_model_is_left_and_starts_when_one_returns() {
    let computer = picked_up();
    computer.set_models(&[SOL]);
    mark(&computer, "codex", AvailabilityStatus::Unavailable);
    change(&computer, "tidy-imports");
    computer.wake("2030-01-06T08:00:00Z");
    assert!(computer.runtime.started().is_empty());
    assert!(computer.record("tidy-imports").claim.is_none());

    mark(&computer, "codex", AvailabilityStatus::Available);
    computer.wake("2030-01-06T08:01:00Z");

    assert_eq!(models(&computer), ["gpt-6.1-sol"]);
}

#[test]
fn work_starts_once_while_github_cannot_be_reached() {
    let computer = picked_up();
    let mut github = computer.connect_github();
    change(&computer, "tidy-imports");
    computer.wake("2030-01-06T08:00:00Z");
    assert_eq!(github.issues("acme/demo").unwrap().len(), 1);

    // The next sweep cannot read what happened to that todo.
    github.stop().unwrap();
    change(&computer, "sort-tests");
    computer.wake("2030-01-06T08:31:00Z");
    assert_eq!(computer.runtime.started().len(), 2);
    github.resume().unwrap();
    computer.wake("2030-01-06T08:32:00Z");

    assert_eq!(computer.runtime.started().len(), 2);
}

/// A record from before an orchestrator's role had its present name carries
/// the old one in its key.
#[test]
fn an_orchestrator_recorded_under_a_retired_name_goes_on_in_its_own_conversation() {
    let computer = picked_up();
    change(&computer, "tidy-imports");
    computer.wake("2030-01-06T08:00:00Z");
    let [(session, _)] = &computer.runtime.started()[..] else {
        unreachable!("one conversation works on the todo");
    };
    let db = computer.db();
    for (table, column) in [
        ("session_bindings", "evidence"),
        ("runtime_bindings", "request"),
    ] {
        let renamed = format!(
            "UPDATE {table} SET
                 semantic_key = replace(semantic_key, ':todo-owner:', ':todo-orchestrator:'),
                 {column} = replace({column}, ':todo-owner:', ':todo-orchestrator:')"
        );
        assert_eq!(db.conn().execute(&renamed, []).unwrap(), 1);
    }
    drop(db);
    computer.unclaim(session, "tidy-imports");
    computer.runtime.set(session, SessionState::InputReady);

    computer.wake("2030-01-06T08:01:00Z");

    assert_eq!(computer.runtime.started().len(), 1);
    assert_eq!(computer.runtime.received(session).len(), 1);
}

/// The operator marks everything on `profile`.
fn mark(computer: &Computer, profile: &str, status: AvailabilityStatus) {
    mark_availability(
        &computer.home,
        &Availability {
            profile: ProfileName::parse(profile).unwrap(),
            model: None,
            status,
            until: None,
            reason: (status == AvailabilityStatus::Unavailable).then(|| "capacity".into()),
        },
        at("2030-01-06T08:00:00Z"),
    )
    .unwrap();
}
