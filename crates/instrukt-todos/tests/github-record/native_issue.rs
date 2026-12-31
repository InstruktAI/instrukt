//! What the record does with GitHub's answers about Issue Types, groups and
//! prerequisites.

use instrukt_runner::interfaces::{ReflectionScope, TodoKind};
use instrukt_test_support::github::{IssueSeed, RecordedRequest};
use instrukt_todos::work::UpdateRequest;
use jiff::SignedDuration;
use serde_json::{Value, json};

use crate::computer::{Computer, EVERY_TYPE, REPOSITORY, answer, pass, slug};
use TodoKind::{Bug, Change, Feature};

/// How many of `requests` are `method` on a path ending in `path`.
fn count(requests: &[RecordedRequest], method: &str, path: &str) -> usize {
    requests
        .iter()
        .filter(|request| request.method == method && request.path.ends_with(path))
        .count()
}

#[test]
fn refused_issue_type_patch_settles_to_kind_label_fallback() {
    let computer = Computer::new(&["Feature", "Change"]);
    computer
        .github()
        .set_refuse_unsupported_issue_types(REPOSITORY, true)
        .unwrap();
    computer.create("refused-bug", Bug, "GitHub refuses this type.");
    let requests = computer.sweep();

    assert!(
        requests
            .iter()
            .any(|request| request.method == "PATCH" && request.status == 422),
        "GitHub refuses the assignment"
    );
    assert_eq!(computer.issue_type("refused-bug"), None);
    insta::assert_debug_snapshot!(computer.labels("refused-bug"), @r#"
    {
        "instrukt",
        "kind:bug",
        "status:active",
    }
    "#);
    insta::assert_snapshot!(computer.reflection("refused-bug"), @"reflected");
}

#[test]
fn structural_holder_converges_issue_type_on_upgrade() {
    let computer = Computer::new(&["Bug"]);
    computer.create("parent-holder", Feature, "Holder parent.");
    computer.file("holder-child", Change, "Child.", Some("parent-holder"), &[]);
    computer.sweep();
    computer
        .github()
        .edit_issue(REPOSITORY, computer.number("parent-holder"), |issue| {
            issue.labels.push("team-owned".into());
        })
        .unwrap();
    computer.forget_native_state();
    computer
        .github()
        .set_issue_types(REPOSITORY, EVERY_TYPE)
        .unwrap();

    computer.round();
    insta::assert_debug_snapshot!(computer.issue_type("parent-holder"), @r#"
    Some(
        "Feature",
    )
    "#);
    insta::assert_debug_snapshot!(computer.labels("parent-holder"), @r#"
    {
        "instrukt",
        "status:holder",
        "team-owned",
    }
    "#);
    // The outcome is recorded: a later pass writes nothing.
    computer.idle();
}

#[test]
fn changing_kind_to_unsupported_type_clears_stale_remote_issue_type() {
    let computer = Computer::new(&["Feature", "Bug", "Task"]);
    computer.create("retyped-work", Feature, "Initially a feature.");
    computer.sweep();
    insta::assert_debug_snapshot!(computer.issue_type("retyped-work"), @r#"
    Some(
        "Feature",
    )
    "#);

    computer.update(
        "retyped-work",
        UpdateRequest {
            kind: Some(Change),
            ..Default::default()
        },
    );
    let requests = computer.round();
    let patches: Vec<Value> = requests
        .iter()
        .filter(|request| request.method == "PATCH" && request.path.ends_with("/issues/1"))
        .map(|request| serde_json::from_str(&request.body).unwrap())
        .collect();
    assert_eq!(patches.len(), 3, "two of the type, one of the presentation");
    assert_eq!(
        patches.iter().filter(|p| p.get("type").is_some()).count(),
        2,
        "one assignment and one clear"
    );
    assert_eq!(computer.issue_type("retyped-work"), None);
    insta::assert_debug_snapshot!(computer.labels("retyped-work"), @r#"
    {
        "instrukt",
        "kind:change",
        "status:active",
    }
    "#);
    insta::assert_snapshot!(computer.reflection("retyped-work"), @"reflected");
}

#[test]
fn rate_limited_type_patch_retries_without_settling_kind_label() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("rl-typed", Change, "Limited on its type.");
    computer.limit(
        "PATCH",
        "/issues/1",
        computer.now() + SignedDuration::from_secs(90),
    );
    computer.sweep();
    assert_eq!(computer.issue_type("rl-typed"), None);
    insta::assert_debug_snapshot!(computer.labels("rl-typed"), @r#"
    {
        "instrukt",
        "status:active",
    }
    "#);

    computer.round();
    insta::assert_debug_snapshot!(computer.issue_type("rl-typed"), @r#"
    Some(
        "Change",
    )
    "#);
    insta::assert_snapshot!(computer.reflection("rl-typed"), @"reflected");
}

#[test]
fn sweep_reopens_cleared_remote_issue_type_without_body_patch() {
    let computer = Computer::new(&["Change"]);
    computer.create("swept-change", Change, "Has a native type.");
    computer.sweep();
    // A collaborator clears the type and leaves labels and text alone.
    computer
        .github()
        .set_issue_type(REPOSITORY, computer.number("swept-change"), None)
        .unwrap();

    let requests = computer.sweep();
    insta::assert_debug_snapshot!(computer.issue_type("swept-change"), @r#"
    Some(
        "Change",
    )
    "#);
    assert_eq!(
        count(&requests, "PATCH", "/issues/1"),
        1,
        "the type alone is written again"
    );
}

#[test]
fn sweep_observing_matching_remote_type_supersedes_unavailable_and_strips_kind_label() {
    let computer = Computer::new(&["Change"]);
    computer.create("swept-bug", Bug, "Its type is not available yet.");
    computer.sweep();
    insta::assert_debug_snapshot!(computer.labels("swept-bug"), @r#"
    {
        "instrukt",
        "kind:bug",
        "status:active",
    }
    "#);

    // The organization adds the type and someone sets it on the issue.
    let github = computer.github();
    github
        .set_issue_types(REPOSITORY, &["Change", "Bug"])
        .unwrap();
    github
        .set_issue_type(REPOSITORY, computer.number("swept-bug"), Some("Bug"))
        .unwrap();
    computer.sweep();
    insta::assert_debug_snapshot!(computer.labels("swept-bug"), @r#"
    {
        "instrukt",
        "status:active",
    }
    "#);
}

#[test]
fn interrupted_blocker_post_reconciles_via_get_without_duplicate_post() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("managed-blocker", Change, "Blocks.");
    computer.create("watched-item", Change, "Is blocked.");
    computer.sweep();
    let blocker = computer.number("managed-blocker");
    let path = format!(
        "/issues/{}/dependencies/blocked_by",
        computer.number("watched-item")
    );

    // GitHub accepts the link and the connection ends before its answer.
    computer.after("watched-item", &["managed-blocker"]);
    computer
        .github()
        .accept_then_drop_once("POST", &path)
        .unwrap();
    let interrupted = computer.round();
    assert_eq!(count(&interrupted, "POST", &path), 1);

    let reconciled = computer.round();
    assert_eq!(count(&reconciled, "POST", &path), 0);
    assert_eq!(computer.blockers("watched-item"), vec![blocker]);
    insta::assert_snapshot!(computer.reflection("watched-item"), @"reflected");
}

#[test]
fn clearing_managed_prerequisites_preserves_unowned_github_blockers() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("managed-blocker", Change, "Recorded prerequisite.");
    computer.create("manual-blocker", Change, "Linked by hand on GitHub.");
    computer.create("watched-item", Change, "Has both.");
    computer.sweep();
    let managed = computer.number("managed-blocker");
    let manual = computer.number("manual-blocker");
    computer
        .github()
        .seed_blocked_by(REPOSITORY, computer.number("watched-item"), manual)
        .unwrap();
    computer.after("watched-item", &["managed-blocker"]);
    computer.round();
    assert_eq!(computer.blockers("watched-item"), vec![manual, managed]);

    computer.after("watched-item", &[]);
    computer.round();
    assert_eq!(computer.blockers("watched-item"), vec![manual]);
}

#[test]
fn replacing_native_prerequisite_uses_bounded_native_calls() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("cost-prereq", Change, "First.");
    computer.create("cost-prereq-2", Change, "Second.");
    computer.sweep();
    computer.file("cost-child", Change, "Depends.", None, &["cost-prereq"]);
    computer.round();
    assert_eq!(
        computer.blockers("cost-child"),
        vec![computer.number("cost-prereq")]
    );

    computer.after("cost-child", &["cost-prereq-2"]);
    computer.charged();
    let requests = computer.round();
    let mut native: Vec<&str> = requests
        .iter()
        .filter(|request| {
            ["/sub_issue", "/parent", "/dependencies/blocked_by"]
                .iter()
                .any(|part| request.path.contains(part))
        })
        .map(|request| request.method.as_str())
        .collect();
    native.sort_unstable();
    assert_eq!(native, ["DELETE", "POST"], "no inventory is read");
    assert_eq!(
        computer.charged().values().sum::<u64>(),
        requests.iter().filter(|r| r.status != 304).count() as u64,
        "every charged call is recorded"
    );
    assert_eq!(
        computer.blockers("cost-child"),
        vec![computer.number("cost-prereq-2")]
    );
}

#[test]
fn settled_native_state_spends_zero_calls_on_idle_pass() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("cost-parent", Feature, "Parent.");
    computer.create("cost-prereq", Change, "Available.");
    computer.sweep();
    computer.create("cost-missing", Change, "Has no issue.");
    computer.next("POST", "/issues", answer(422, "refused"));
    computer.round();
    computer.file(
        "cost-child",
        Change,
        "In a group, with an available and a missing prerequisite.",
        Some("cost-parent"),
        &["cost-prereq", "cost-missing"],
    );
    computer.round();
    assert_eq!(
        computer.parent("cost-child"),
        Some(computer.number("cost-parent"))
    );
    assert_eq!(
        computer.blockers("cost-child"),
        vec![computer.number("cost-prereq")]
    );

    computer.charged();
    computer.idle();
    assert!(computer.charged().is_empty());
}

#[test]
fn clearing_multiple_absent_blockers_lists_blocked_by_once() {
    let computer = Computer::new(&["Change"]);
    computer.create("memo-p1", Change, "First.");
    computer.create("memo-p2", Change, "Second.");
    computer.sweep();
    computer.file("memo-child", Change, "Both.", None, &["memo-p1", "memo-p2"]);
    computer.round();
    let child = computer.number("memo-child");
    assert_eq!(computer.blockers("memo-child").len(), 2);

    // Both links are already gone on GitHub.
    let path = format!("/issues/{child}/dependencies/blocked_by");
    for blocker in ["memo-p1", "memo-p2"] {
        let id = computer.issue(blocker)["id"].as_u64().unwrap();
        computer.next("DELETE", &format!("{path}/{id}"), answer(404, "Not Found"));
    }
    let mut none = answer(200, "");
    none.body = json!([]);
    computer.next("GET", &path, none);
    computer.after("memo-child", &[]);
    let requests = computer.round();
    assert_eq!(count(&requests, "GET", &path), 1);
    insta::assert_snapshot!(computer.reflection("memo-child"), @"reflected");
}

#[test]
fn gone_prerequisite_target_settles_per_link_without_blocking_reflection() {
    let computer = Computer::new(&["Change"]);
    computer.create("gone-prereq", Change, "Deleted later.");
    computer.sweep();
    computer.create("ok-prereq", Change, "Healthy.");
    computer.round();
    let gone = computer.number("gone-prereq");
    computer.file(
        "gone-child",
        Change,
        "Depends on a deleted issue and a live one.",
        None,
        &["gone-prereq", "ok-prereq"],
    );
    computer
        .work()
        .remove(computer.project(), &slug("gone-prereq"))
        .unwrap();
    computer.round();
    computer.forget_native_state();

    computer.next(
        "GET",
        &format!("/issues/{gone}"),
        answer(410, "This issue was deleted"),
    );
    computer.round();
    assert!(
        computer
            .blockers("gone-child")
            .contains(&computer.number("ok-prereq"))
    );
    insta::assert_debug_snapshot!(computer.issue_type("gone-child"), @r#"
    Some(
        "Change",
    )
    "#);
    insta::assert_snapshot!(computer.description("gone-child"), @"
    <!-- instrukt:todo:<id> -->
    **Kind:** change · **Status:** active
    **Prerequisites:** gone-prereq

    ## Intent

    Depends on a deleted issue and a live one.
    ");
    insta::assert_snapshot!(computer.reflection("gone-child"), @"GitHub refused prerequisite link to `gone-prereq`: issue #1 was deleted from this repository");
    computer.idle();
}

#[test]
fn group_target_bound_to_pull_request_in_moved_repo_is_refused_without_mutating() {
    const MOVED: &str = "fixture/moved";
    let computer = Computer::new(EVERY_TYPE);
    computer.create("pr-bound-parent", Feature, "Reflected before the move.");
    computer.sweep();
    let parent = computer.number("pr-bound-parent");

    // In the repository the project moves to, that number is a pull request.
    let github = computer.github();
    github.add_repo(MOVED).unwrap();
    github.set_issue_types(MOVED, EVERY_TYPE).unwrap();
    let pull = github
        .seed_pull_request(
            MOVED,
            IssueSeed {
                title: "Existing pull request".into(),
                body: String::new(),
                labels: Vec::new(),
                closed: false,
                login: Some("alice".into()),
            },
        )
        .unwrap();
    assert_eq!(pull, parent);
    computer.configure(REPOSITORY, MOVED);
    computer.file(
        "child-of-pr",
        Change,
        "Its parent's number is a pull request.",
        Some("pr-bound-parent"),
        &[],
    );
    let requests = computer.round();
    assert_eq!(
        count(&requests, "POST", &format!("/issues/{pull}/sub_issues")),
        0
    );
    insta::assert_snapshot!(computer.reflection("child-of-pr"), @"GitHub refused group link to `pr-bound-parent`: issue #1 is a pull request, not an issue");
}

#[test]
fn stale_parent_identity_mismatch_refuses_detach_without_mutating() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("old-parent", Feature, "Original parent.");
    computer.sweep();
    computer.file("detached-child", Change, "Leaves.", Some("old-parent"), &[]);
    computer.round();
    let parent = computer.issue("old-parent");
    let number = computer.number("old-parent");

    computer.group("detached-child", None);
    let mut other = answer(200, "");
    other.body = json!({
        "number": number,
        "id": parent["id"].as_u64().unwrap() + 999,
        "title": "Different remote issue",
        "state": "open",
        "labels": []
    });
    computer.next("GET", &format!("/issues/{number}"), other);
    let requests = computer.round();
    assert_eq!(
        count(&requests, "DELETE", &format!("/issues/{number}/sub_issue")),
        0
    );
    insta::assert_snapshot!(computer.reflection("detached-child"), @"GitHub refused removing group link from `old-parent`: issue #1 does not match recorded issue identity in this repository");
}

#[test]
fn rate_limited_group_link_post_retries_without_settling_fallback_line() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("rl-parent", Feature, "Parent.");
    computer.sweep();
    let parent = computer.number("rl-parent");
    computer.file("rl-child", Change, "Limited.", Some("rl-parent"), &[]);
    computer.limit(
        "POST",
        &format!("/issues/{parent}/sub_issues"),
        computer.now() + SignedDuration::from_secs(90),
    );
    computer.round();
    assert_eq!(computer.parent("rl-child"), None);
    insta::assert_snapshot!(computer.description("rl-child"), @"
    <!-- instrukt:todo:<id> -->
    **Kind:** change · **Status:** active

    ## Intent

    Limited.
    ");

    computer.round();
    assert_eq!(computer.parent("rl-child"), Some(parent));
    insta::assert_snapshot!(computer.reflection("rl-child"), @"reflected");
}

#[test]
fn refused_group_link_survives_subsequent_body_update() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("refused-parent", Feature, "Refuses.");
    computer.create("pres-child", Change, "Initial intent.");
    computer.sweep();
    let parent = computer.number("refused-parent");
    computer.group("pres-child", Some("refused-parent"));
    computer.next(
        "POST",
        &format!("/issues/{parent}/sub_issues"),
        answer(422, "Sub-issues refused here"),
    );
    computer.round();

    computer.write("pres-child", "input", "Updated intent.");
    computer.round();
    insta::assert_snapshot!(computer.description("pres-child"), @"
    <!-- instrukt:todo:<id> -->
    **Kind:** change · **Status:** active
    **Group:** refused-parent

    ## Intent

    Updated intent.
    ");
    insta::assert_snapshot!(computer.reflection("pres-child"), @"GitHub refused group link to `refused-parent`: Sub-issues refused here");
}

#[test]
fn refused_group_move_detaches_old_parent_without_retrying_refused_target() {
    let computer = Computer::new(&["Feature", "Change"]);
    computer.create("move-group-a", Feature, "Original parent.");
    computer.create("move-group-b", Feature, "Replacement parent.");
    computer.sweep();
    computer.file("move-child", Change, "Moves.", Some("move-group-a"), &[]);
    computer.round();
    assert_eq!(
        computer.parent("move-child"),
        Some(computer.number("move-group-a"))
    );

    computer.group("move-child", Some("move-group-b"));
    computer.next(
        "POST",
        &format!("/issues/{}/sub_issues", computer.number("move-group-b")),
        answer(422, "Sub-issues disabled on target"),
    );
    computer.round();
    assert_eq!(computer.parent("move-child"), None);
    insta::assert_snapshot!(computer.description("move-child"), @"
    <!-- instrukt:todo:<id> -->
    **Kind:** change · **Status:** active
    **Group:** move-group-b

    ## Intent

    Moves.
    ");
    insta::assert_snapshot!(computer.reflection("move-child"), @"GitHub refused group link to `move-group-b`: Sub-issues disabled on target");
    computer.idle();
}

#[test]
fn interrupted_final_presentation_patch_stays_owed_after_native_links_converge() {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("pres-prereq", Change, "Prerequisite.");
    computer.next("POST", "/issues", answer(422, "temporarily refused"));
    computer.sweep();
    computer.file("pres-child", Change, "Depends.", None, &["pres-prereq"]);
    computer.round();
    insta::assert_snapshot!(computer.description("pres-child"), @"
    <!-- instrukt:todo:<id> -->
    **Kind:** change · **Status:** active
    **Prerequisites:** pres-prereq

    ## Intent

    Depends.
    ");

    // The prerequisite gets its issue and the link lands, but the update that
    // drops the line fails.
    computer.write("pres-prereq", "input", "Ready to create.");
    computer.next(
        "PATCH",
        &format!("/issues/{}", computer.number("pres-child")),
        answer(500, "internal server error"),
    );
    computer.round();
    if computer.blockers("pres-child").is_empty() {
        // The child was reflected before its prerequisite had an issue.
        computer.round();
    }
    assert_eq!(
        computer.blockers("pres-child"),
        vec![computer.number("pres-prereq")]
    );
    insta::assert_snapshot!(computer.description("pres-child"), @"
    <!-- instrukt:todo:<id> -->
    **Kind:** change · **Status:** active
    **Prerequisites:** pres-prereq

    ## Intent

    Depends.
    ");

    // No link is left to write, and the presentation is still owed.
    computer.round();
    insta::assert_snapshot!(computer.description("pres-child"), @"
    <!-- instrukt:todo:<id> -->
    **Kind:** change · **Status:** active

    ## Intent

    Depends.
    ");
}

#[test]
fn concurrent_local_prerequisite_edit_during_native_flush_schedules_only_new_link() {
    let computer = Computer::new(&["Change"]);
    computer.create("conc-parent", Change, "Parent.");
    computer.create("conc-prereq", Change, "Added while reflecting.");
    computer.sweep();
    let parent = computer.number("conc-parent");
    let path = format!("/issues/{parent}/sub_issues");
    computer.file("conc-child", Change, "Child.", Some("conc-parent"), &[]);

    // Another process is reflecting the group link when the edit is recorded.
    let paused = computer.github().pause_once("POST", &path).unwrap();
    let (work, project) = (computer.work(), computer.project().clone());
    let reflecting = std::thread::spawn(move || {
        pass(
            &work,
            &project,
            &ReflectionScope::Notices(Default::default()),
        )
        .unwrap();
    });
    assert!(
        paused.wait_until_received(std::time::Duration::from_secs(30)),
        "the pass never reached the group link"
    );
    computer.after("conc-child", &["conc-prereq"]);
    drop(paused);
    reflecting.join().unwrap();
    assert_eq!(computer.parent("conc-child"), Some(parent));
    assert!(computer.blockers("conc-child").is_empty());

    let requests = computer.round();
    assert_eq!(
        computer.blockers("conc-child"),
        vec![computer.number("conc-prereq")]
    );
    assert_eq!(count(&requests, "POST", &path), 0);
}
