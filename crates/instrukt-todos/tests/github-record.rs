//! `project/instrukt/spec/feature/work/github-record`: a developer finds a
//! todo's kind, group, prerequisites and completion on its GitHub issue.
//!
//! Each pass runs as a process of its own against the recorded work and a
//! fake GitHub. What needs the command, the runner or a session is in the
//! CLI crate's file of the same name.
#![cfg(test)]

#[path = "github-record/board.rs"]
mod board;
#[path = "github-record/computer.rs"]
mod computer;
#[path = "github-record/labels.rs"]
mod labels;
#[path = "github-record/mentions.rs"]
mod mentions;
#[path = "github-record/native_issue.rs"]
mod native_issue;
#[path = "github-record/pulls.rs"]
mod pulls;
#[path = "support/reflecting.rs"]
mod reflecting;
#[path = "github-record/sweep.rs"]
mod sweep;

use computer::{Computer, EVERY_TYPE, REPOSITORY, answer, slug};
use instrukt_core::ids::CommitSha;
use instrukt_core::state_db::rusqlite::params;
use instrukt_runner::interfaces::TodoKind::{Bug, Change, Feature};
use instrukt_test_support::repo;

// spec: project/instrukt/spec/feature/work/github-record UC-GR20
#[test]
fn follows_group_across_creation_move_and_removal() {
    let computer = Computer::new(EVERY_TYPE);
    let github = computer.github();
    let children = |parent: &str| {
        github
            .sub_issues(REPOSITORY, computer.number(parent))
            .unwrap()
    };
    // The child is grouped while its parent still waits for an issue.
    computer.create("grouped-child", Change, "Child work item.");
    computer.sweep();
    let child = computer.number("grouped-child");
    computer.create("parent-a", Feature, "Parent group A.");
    computer.group("grouped-child", Some("parent-a"));
    computer.next("POST", "/issues", answer(409, "temporary conflict"));
    computer.round();
    assert_eq!(computer.parent("grouped-child"), None);

    // Its parent's issue is enough to link it, in whichever order the pass
    // reaches the two.
    computer.round();
    if computer.parent("grouped-child").is_none() {
        computer.round();
    }
    assert_eq!(children("parent-a"), vec![child]);
    insta::assert_snapshot!(
        "ungrouped-description",
        computer.description("grouped-child")
    );

    computer.create("parent-b", Feature, "Parent group B.");
    computer.round();
    computer.group("grouped-child", Some("parent-b"));
    computer.round();
    assert_eq!(children("parent-a"), Vec::<u64>::new());
    assert_eq!(children("parent-b"), vec![child]);

    computer.group("grouped-child", None);
    computer.round();
    assert_eq!(computer.parent("grouped-child"), None);
    insta::assert_snapshot!(
        "ungrouped-description",
        computer.description("grouped-child")
    );

    computer.group("grouped-child", Some("parent-a"));
    computer.next(
        "POST",
        &format!("/issues/{}/sub_issues", computer.number("parent-a")),
        answer(422, "Sub-issues disabled for this parent"),
    );
    computer.round();
    assert_eq!(computer.parent("grouped-child"), None);
    insta::assert_snapshot!(computer.description("grouped-child"), @"
    <!-- instrukt:todo:<id> -->
    **Kind:** change · **Status:** active
    **Group:** parent-a

    ## Intent

    Child work item.
    ");
    insta::assert_snapshot!(computer.reflection("grouped-child"), @"GitHub refused group link to `parent-a`: Sub-issues disabled for this parent");
    computer.idle();
}

// spec: project/instrukt/spec/feature/work/github-record UC-GR21
#[test]
fn sees_native_and_unavailable_prerequisites() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("prereq-ok", Change, "Available prerequisite.");
    computer.create("prereq-next", Change, "Replacement prerequisite.");
    computer.sweep();
    computer.create("prereq-missing", Change, "Missing prerequisite.");
    computer.next("POST", "/issues", answer(422, "Issue creation refused"));
    computer.round();

    computer.file(
        "dependent",
        Change,
        "Depends on two prerequisites.",
        None,
        &["prereq-ok", "prereq-missing"],
    );
    computer.round();
    assert_eq!(
        computer.blockers("dependent"),
        vec![computer.number("prereq-ok")]
    );
    insta::assert_snapshot!(computer.description("dependent"), @"
    <!-- instrukt:todo:<id> -->
    **Kind:** change · **Status:** active
    **Prerequisites:** prereq-missing

    ## Intent

    Depends on two prerequisites.
    ");
    insta::assert_snapshot!(computer.reflection("dependent"), @"cannot reflect prerequisite link to `prereq-missing`: target has no GitHub issue in this repository");

    computer.after("dependent", &["prereq-next"]);
    computer.round();
    assert_eq!(
        computer.blockers("dependent"),
        vec![computer.number("prereq-next")]
    );
    insta::assert_snapshot!("no-prerequisite-line", computer.description("dependent"));
    insta::assert_snapshot!(computer.reflection("dependent"), @"reflected");

    computer.after("dependent", &[]);
    computer.round();
    assert_eq!(computer.blockers("dependent"), Vec::<u64>::new());
    insta::assert_snapshot!("no-prerequisite-line", computer.description("dependent"));
}

// spec: project/instrukt/spec/feature/work/github-record UC-GR22
#[test]
fn finds_existing_work_by_issue_type() {
    let computer = Computer::new(&["Feature"]);
    // An issue reflected before native types, with a collaborator's label.
    computer.create("upgrade-change", Change, "Existing reflected change.");
    computer.sweep();
    let change = computer.number("upgrade-change");
    let github = computer.github();
    github
        .edit_issue(REPOSITORY, change, |issue| {
            issue.labels.push("team-owned".into());
        })
        .unwrap();
    assert!(computer.labels("upgrade-change").contains("kind:change"));
    computer.forget_native_state();
    // This organization has the Change type and lacks Bug.
    github
        .set_issue_types(REPOSITORY, &["Change", "Feature"])
        .unwrap();

    computer.round();
    insta::assert_debug_snapshot!(computer.issue_type("upgrade-change"), @r#"
    Some(
        "Change",
    )
    "#);
    insta::assert_debug_snapshot!(computer.labels("upgrade-change"), @r#"
    {
        "instrukt",
        "status:active",
        "team-owned",
    }
    "#);

    computer.create("unsupported-bug", Bug, "Has no matching type.");
    computer.round();
    assert_eq!(computer.issue_type("unsupported-bug"), None);
    insta::assert_debug_snapshot!(computer.labels("unsupported-bug"), @r#"
    {
        "instrukt",
        "kind:bug",
        "status:active",
    }
    "#);
    insta::assert_snapshot!(computer.reflection("unsupported-bug"), @"reflected");

    // A sweep reads both issues and writes neither again.
    let requests = computer.sweep();
    assert!(
        requests
            .iter()
            .any(|r| r.method == "GET" && r.path.ends_with(&format!("/issues/{change}")))
    );
    assert!(requests.iter().all(|r| r.method != "PATCH"));
}

// spec: project/instrukt/spec/feature/work/github-record UC-GR23
#[test]
fn existing_finished_group_closes_on_the_next_pass() {
    let computer = Computer::new(EVERY_TYPE);
    let github = computer.github();
    let root = &computer.project().root;
    let head = CommitSha::parse(&repo::git(root, ["rev-parse", "HEAD"]).unwrap()).unwrap();
    computer.create("prior-group", Change, "Finished before holders completed.");
    computer.sweep();
    for child in ["prior-a", "prior-b"] {
        computer.file(child, Change, "A child.", Some("prior-group"), &[]);
    }
    computer.round();
    let group = computer.show("prior-group").record;
    let number = computer.number("prior-group");
    let mut children = vec![computer.number("prior-a"), computer.number("prior-b")];
    children.sort_unstable();
    assert_eq!(computer.issue("prior-group")["state"], "open");
    insta::assert_snapshot!(board::status(&computer, "prior-group"), @"active");

    // Both children are delivered, and the group is left as a release that
    // did not complete holders recorded and reflected it.
    for child in ["prior-a", "prior-b"] {
        computer
            .work()
            .deliver(computer.project(), &slug(child), &head)
            .unwrap();
    }
    let (id, revision) = (group.id.to_string(), group.revision);
    computer.left_behind(
        "UPDATE todos SET status = 'structural_holder', revision = ?2 WHERE id = ?1",
        params![id, revision],
    );
    computer.left_behind(
        "UPDATE reflections SET pending = 0, remote_revision = ?2 WHERE todo_id = ?1",
        params![id, revision],
    );
    assert_eq!(computer.issue("prior-group")["state"], "open");

    computer.round();
    let closed = computer.issue("prior-group");
    assert_eq!(closed["state"], "closed");
    assert_eq!(closed["state_reason"], "completed");
    assert!(computer.labels("prior-group").contains("status:delivered"));
    insta::assert_snapshot!(board::status(&computer, "prior-group"), @"delivered");
    let mut linked = github.sub_issues(REPOSITORY, number).unwrap();
    linked.sort_unstable();
    assert_eq!(linked, children);
    for child in ["prior-a", "prior-b"] {
        assert_eq!(computer.issue(child)["state_reason"], "completed");
    }
    computer.idle();
}
