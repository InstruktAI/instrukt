//! What a sweep asks GitHub when nothing changed, and that a change is still
//! found when the credential was renewed in between.

use instrukt_runner::interfaces::TodoKind::Change;
use instrukt_test_support::github::{PullSeed, RecordedRequest};
use instrukt_test_support::repo;
use instrukt_todos::work::Work;
use serde_json::json;

use crate::computer::{Computer, EVERY_TYPE, REPOSITORY};

/// Two reflected todos, the first with a pull request the reviewer saw, and
/// the runner service that swept them. The pull request and its review.
fn swept(computer: &Computer) -> (Work, u64, u64) {
    computer.create("reviewed", Change, "Has a pull request.");
    computer.create("plain", Change, "Has an issue.");
    computer.sweep();
    let github = computer.github();
    let root = &computer.project().root;
    repo::git(root, ["update-ref", "refs/remotes/origin/main", "main"]).unwrap();
    let built = repo::git(
        root,
        ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "built"],
    )
    .unwrap();
    let main = repo::git(root, ["rev-parse", "main"]).unwrap();
    github.set_branch(REPOSITORY, "main", &main).unwrap();
    github.set_branch(REPOSITORY, "built", &built).unwrap();
    let pull = github
        .seed_pull(
            REPOSITORY,
            PullSeed {
                title: "reviewed".into(),
                head: "built".into(),
                base: "main".into(),
                draft: false,
                login: Some("alice".into()),
                association: None,
                fork: None,
            },
        )
        .unwrap();
    computer.link_pull("reviewed", pull);
    let review = github
        .seed_review(
            REPOSITORY,
            pull,
            "instruktai-reviewer[bot]",
            "COMMENTED",
            "Looks fine.",
        )
        .unwrap();
    let service = computer.service();
    computer.sweep_of(&service, 1);
    (service, pull, review)
}

/// What `requests` asked GitHub besides the credential itself, as the status
/// it was answered with and the path's end.
fn asked(requests: &[RecordedRequest]) -> Vec<(u16, &str)> {
    requests
        .iter()
        .filter(|request| {
            !request.path.starts_with("/app")
                && !request.path.starts_with("/installation")
                && !(request.path == "/graphql" && request.json()["variables"].is_null())
        })
        .map(|request| {
            let end = request.path.rsplit('/').next().unwrap();
            (request.status, end)
        })
        .collect()
}

#[test]
fn a_renewed_credential_costs_each_read_once_and_nothing_behind_it() {
    let computer = Computer::new(EVERY_TYPE);
    let (service, _, _) = swept(&computer);

    // The credential lives: GitHub answers that nothing changed, for free.
    let same = computer.sweep_of(&service, 30);
    let free = asked(&same)
        .iter()
        .filter(|(status, _)| *status == 304)
        .count();

    // It expired: every answer comes in full, and is the one already settled.
    let renewed = computer.sweep_of(&service, 35);
    let paid = asked(&renewed);
    assert!(paid.iter().all(|(status, _)| *status == 200), "{paid:?}");
    for behind in ["events", "graphql"] {
        assert!(paid.iter().all(|(_, end)| *end != behind), "{paid:?}");
    }
    assert_eq!(paid.len(), asked(&same).len(), "{paid:?}");

    let after = computer.sweep_of(&service, 5);
    let again = asked(&after)
        .iter()
        .filter(|(status, _)| *status == 304)
        .count();
    assert_eq!(again, free, "the renewed validators are kept");
}

#[test]
fn a_sweep_that_finds_nothing_changed_is_free_and_still_sees_a_pull_request_close() {
    let computer = Computer::new(EVERY_TYPE);
    let (service, pull, _) = swept(&computer);
    let same = computer.sweep_of(&service, 30);
    let free = asked(&same);
    assert!(free.iter().all(|(status, _)| *status == 304), "{free:?}");
    // Its comments are read for the todo and for its review; once it is
    // closed, for the todo alone.
    let review_reads = |requests: &[RecordedRequest]| {
        let reads = asked(requests);
        reads.iter().filter(|(_, end)| *end == "reviews").count()
    };
    assert_eq!(review_reads(&same), 2);
    computer
        .github()
        .edit_issue(REPOSITORY, pull, |issue| issue.closed = true)
        .unwrap();
    computer.sweep_of(&service, 5);
    assert_eq!(review_reads(&computer.sweep_of(&service, 5)), 1);
}

#[test]
fn what_changed_while_the_credential_was_renewed_is_found() {
    let computer = Computer::new(EVERY_TYPE);
    let (service, pull, review) = swept(&computer);
    let github = computer.github();
    github
        .set_collaborator_permission(REPOSITORY, "alice", "write")
        .unwrap();
    let number = computer.number("plain");
    github
        .seed_event(
            REPOSITORY,
            number,
            json!({"event": "labeled", "label": {"name": "on-hold"}, "actor": {"login": "alice"}, "created_at": "2030-01-10T12:30:00Z"}),
        )
        .unwrap();
    github
        .edit_issue(REPOSITORY, number, |issue| {
            issue.labels.push("on-hold".into())
        })
        .unwrap();
    github
        .edit_review(REPOSITORY, pull, review, None, "Looks wrong after all.")
        .unwrap();

    let renewed = computer.sweep_of(&service, 65);
    assert!(computer.show("plain").record.hold.is_some());
    let moments = asked(&renewed)
        .iter()
        .filter(|(_, end)| *end == "graphql")
        .count();
    assert!(moments > 0, "the edited review's moment is read");
}
