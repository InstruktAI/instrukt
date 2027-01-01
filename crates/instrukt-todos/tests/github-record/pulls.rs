//! What a delivered todo still asks GitHub about its pull request.

use instrukt_core::ids::CommitSha;
use instrukt_core::state_db::rusqlite::params;
use instrukt_runner::interfaces::TodoKind::Change;
use instrukt_test_support::github::PullSeed;
use instrukt_test_support::repo;
use instrukt_todos::work::{ReflectionStatus, TodoAddress, describe};
use serde_json::json;

use crate::computer::{Computer, EVERY_TYPE, REPOSITORY, answer, slug};

const BRANCH: &str = "finished/work";

/// A reflected todo that was built on [`BRANCH`].
fn built(computer: &Computer) -> String {
    computer.create("finished", Change, "Is delivered.");
    computer.sweep();
    computer.left_behind("UPDATE todos SET branch = ?1", params![BRANCH]);
    computer.show("finished").record.id.to_string()
}

/// Where the reflection of the todo stands, delivered or not.
fn reflection(computer: &Computer, id: &str) -> String {
    let address = TodoAddress {
        slug: slug("finished"),
        identity: Some(id.to_owned()),
    };
    let shown = computer.work().show(computer.project(), &address).unwrap();
    match shown.reflection {
        ReflectionStatus::Reflected => "reflected".into(),
        ReflectionStatus::Pending(reason) => describe(&reason),
    }
}

fn deliver(computer: &Computer) {
    let head = repo::git(&computer.project().root, ["rev-parse", "HEAD"]).unwrap();
    computer
        .work()
        .deliver(
            computer.project(),
            &slug("finished"),
            &CommitSha::parse(&head).unwrap(),
        )
        .unwrap();
}

#[test]
fn a_delivered_todo_without_branch_or_pull_request_waits_for_neither() {
    let computer = Computer::new(EVERY_TYPE);
    let id = built(&computer);
    computer.round();
    insta::assert_snapshot!(reflection(&computer, &id), @"the pull request waits for branch `finished/work` on GitHub");

    deliver(&computer);
    computer.round();
    insta::assert_snapshot!(reflection(&computer, &id), @"reflected");
    assert_eq!(computer.issue("finished")["state"], "closed");
    computer.idle();
    let swept = computer.sweep();
    assert!(swept.is_empty(), "{swept:?}");
}

#[test]
fn a_review_whose_commit_never_reached_the_closed_pull_request_is_tried_at_a_sweep() {
    let computer = Computer::new(EVERY_TYPE);
    let github = computer.github();
    let root = &computer.project().root;
    let head = repo::git(root, ["rev-parse", "HEAD"]).unwrap();
    let reviewed = repo::git(
        root,
        ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "reviewed"],
    )
    .unwrap();
    let id = built(&computer);
    github.set_branch(REPOSITORY, BRANCH, &head).unwrap();
    let pull = github
        .seed_pull(
            REPOSITORY,
            PullSeed {
                title: "finished".into(),
                head: BRANCH.into(),
                base: "main".into(),
                draft: false,
                login: Some("alice".into()),
                association: None,
                fork: None,
            },
        )
        .unwrap();
    computer.write("finished", "review-findings", "Nothing found.\n");
    let record = computer.show("finished").record;
    let findings = record
        .artifacts
        .iter()
        .find(|artifact| artifact.name.as_str() == "review-findings")
        .unwrap();
    let report = &findings.versions[0].digest;
    computer.left_behind(
        "INSERT INTO stamps (todo_id, sequence, fact, at, actor, model_provenance, evidence)
         VALUES (?1, 1000, 'build_verdict', ?2, ?3, 'reported', ?4)",
        params![
            record.id.to_string(),
            computer.now().to_string(),
            json!({"session": "t3:reviewer"}).to_string(),
            json!({"verdict": "approve", "target": reviewed, "report": report.as_str()})
                .to_string(),
        ],
    );
    deliver(&computer);
    computer.round();
    assert_eq!(github.pulls(REPOSITORY).unwrap()[0]["state"], "closed");
    let waiting = reflection(&computer, &id).replace(&reviewed, "<reviewed>");
    insta::assert_snapshot!(waiting, @"the review of commit <reviewed> waits for that commit on pull request #2");
    computer.idle();

    // A person brings the commit to the pull request. Nothing tells this computer.
    github.set_branch(REPOSITORY, BRANCH, &reviewed).unwrap();
    computer.idle();
    computer.sweep();
    let reviews = github.reviews(REPOSITORY, pull).unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0]["commit_id"], reviewed.as_str());
    insta::assert_snapshot!(reflection(&computer, &id), @"reflected");
    computer.idle();
}

#[test]
fn a_pull_request_github_refused_is_looked_up_again_only_at_a_sweep() {
    let computer = Computer::new(EVERY_TYPE);
    let github = computer.github();
    let head = repo::git(&computer.project().root, ["rev-parse", "HEAD"]).unwrap();
    let id = built(&computer);
    github.set_branch(REPOSITORY, BRANCH, &head).unwrap();
    computer.next(
        "POST",
        "/pulls",
        answer(422, "No commits between main and finished/work"),
    );
    computer.round();
    assert!(github.pulls(REPOSITORY).unwrap().is_empty());
    computer.idle();

    // Someone opens it by hand. Nothing tells this computer.
    github
        .seed_pull(
            REPOSITORY,
            PullSeed {
                title: "finished".into(),
                head: BRANCH.into(),
                base: "main".into(),
                draft: false,
                login: Some("alice".into()),
                association: None,
                fork: None,
            },
        )
        .unwrap();
    computer.idle();
    computer.sweep();
    insta::assert_snapshot!(reflection(&computer, &id), @"reflected");
    computer.idle();
}
