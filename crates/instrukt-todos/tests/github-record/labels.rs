//! Which labels the record keeps on an issue, whoever changed them.

use instrukt_runner::interfaces::TodoKind::Change;
use serde_json::json;

use crate::computer::{Computer, EVERY_TYPE, REPOSITORY};

#[test]
fn a_hold_label_from_someone_without_write_access_is_taken_off_again() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("unheld", Change, "Goes on.");
    computer.sweep();
    let github = computer.github();
    let number = computer.number("unheld");
    github
        .set_collaborator_permission(REPOSITORY, "outsider", "read")
        .unwrap();
    github
        .seed_event(
            REPOSITORY,
            number,
            json!({"event": "labeled", "label": {"name": "on-hold"}, "actor": {"login": "outsider"}, "created_at": "2030-01-10T12:00:00Z"}),
        )
        .unwrap();
    github
        .edit_issue(REPOSITORY, number, |issue| {
            issue.labels.push("on-hold".into())
        })
        .unwrap();
    computer.sweep();
    assert!(computer.show("unheld").record.hold.is_none());
    insta::assert_debug_snapshot!(computer.labels("unheld"), @r#"
    {
        "instrukt",
        "status:active",
    }
    "#);
}
