//! What the record does with GitHub's answers about the project board.

use std::collections::BTreeMap;

use instrukt_runner::interfaces::TodoKind;
use instrukt_test_support::github::RecordedRequest;
use instrukt_todos::work::{Selection, UpdateRequest};
use serde_json::{Value, json};

use crate::computer::{Computer, EVERY_TYPE, REPOSITORY, answer, slug};
use TodoKind::{Bug, Change, Feature};

const FIELDS: &str = "/orgs/fixture/projectsV2/1/fields";
const VIEWS: &str = "/orgs/fixture/projectsV2/1/views";

/// What board `number` shows on the card of `name`, by field.
fn card(computer: &Computer, number: u64, name: &str) -> BTreeMap<String, String> {
    let node = computer.issue(name)["node_id"].clone();
    computer
        .github()
        .project_items("fixture", number)
        .unwrap()
        .into_iter()
        .find(|(content, _)| node == content.as_str())
        .map(|(_, values)| values.into_iter().collect())
        .unwrap_or_default()
}

/// The record status the project's board shows for `name`.
pub fn status(computer: &Computer, name: &str) -> String {
    card(computer, 1, name)
        .remove("Record status")
        .unwrap_or_default()
}

/// The board's views as a person reads them, fields by name.
fn views(computer: &Computer) -> Vec<Value> {
    let github = computer.github();
    let fields = github.project_field_details("fixture", 1).unwrap();
    let name = |id: &Value| {
        fields
            .iter()
            .find(|field| field["databaseId"] == *id)
            .unwrap()["name"]
            .clone()
    };
    let mut views: Vec<Value> = github
        .project_views("fixture", 1)
        .unwrap()
        .into_iter()
        .map(|view| {
            let columns: Vec<Value> = view["vertical_group_by"]
                .as_array()
                .unwrap()
                .iter()
                .map(name)
                .collect();
            let sort: Vec<Value> = view["sort_by"]
                .as_array()
                .unwrap()
                .iter()
                .map(|sort| json!([name(&sort[0]), sort[1]]))
                .collect();
            json!([view["name"], view["layout"], view["filter"], columns, sort])
        })
        .collect();
    views.sort_by_key(|view| view[0].as_str().unwrap().to_owned());
    views
}

/// The views instrukt sets up while GitHub offers no sort on `Updated`.
fn owned_views() -> Vec<Value> {
    vec![
        json!([
            "Board",
            "board",
            "",
            ["Record status"],
            [["Needs you", "asc"]]
        ]),
        json!(["Needs you", "table", "needs-you:Yes", [], []]),
    ]
}

/// The reads of the field list and the creations of a view among `requests`.
fn view_calls(requests: &[RecordedRequest]) -> (usize, usize) {
    let count = |method: &str, path: &str| {
        requests
            .iter()
            .filter(|request| request.method == method && request.path == path)
            .count()
    };
    (count("GET", FIELDS), count("POST", VIEWS))
}

#[test]
fn reflected_todos_appear_on_the_chosen_board_and_follow_a_change_of_board() {
    let computer = Computer::new(EVERY_TYPE);
    let github = computer.github();
    // The developer's boards; one has fields of its own, a `Record status`
    // among them with one of instrukt's options and one of theirs.
    github.add_project("fixture", 7).unwrap();
    github.add_project("fixture", 8).unwrap();
    github
        .add_project_field("fixture", 7, "Status", Some(&["Todo", "Done"]))
        .unwrap();
    github
        .add_project_field("fixture", 7, "Estimate", None)
        .unwrap();
    github
        .add_project_field("fixture", 7, "Record status", Some(&["active", "blocked"]))
        .unwrap();
    computer.configure("fixture/1", "fixture/7");
    computer.create("nested-lists", Feature, "Keep list depth.");
    computer.create("parser-depth", Change, "Track list depth.");
    computer.create("renderer", Change, "Render list depth.");
    computer.sweep();
    computer
        .work()
        .freeze(computer.project(), &slug("parser-depth"))
        .unwrap();
    computer.hold("renderer");
    computer.round();
    let board = |number: u64| {
        let cards = ["nested-lists", "parser-depth", "renderer"]
            .map(|name| (name, card(&computer, number, name)));
        json!({
            "fields": github.project_fields("fixture", number).unwrap(),
            "cards": cards,
        })
    };
    let first = board(7);
    insta::assert_json_snapshot!("chosen-board", first);

    // Every card moves to the next board; the first stays as it was left.
    computer.configure("fixture/7", "fixture/8");
    computer.hold("nested-lists");
    computer.update(
        "renderer",
        UpdateRequest {
            release: true,
            ..Default::default()
        },
    );
    computer.round();
    insta::assert_json_snapshot!("next-chosen-board", board(8));
    assert_eq!(board(7), first);

    // Drift costs no call and waits for the next pass that writes a card.
    github
        .remove_project_field("fixture", 8, "Record status")
        .unwrap();
    computer.idle();
}

/// Two reflected todos whose `Record status` field someone removed.
fn two_cards_without_their_field() -> Computer {
    let computer = Computer::new(EVERY_TYPE);
    computer.create("first-card", Bug, "Changes nothing.");
    computer.sweep();
    computer.create("second-card", Bug, "Is held.");
    computer.round();
    computer
        .github()
        .remove_project_field("fixture", 1, "Record status")
        .unwrap();
    computer.hold("second-card");
    computer
}

#[test]
fn a_card_write_failure_after_field_recreation_leaves_that_card_owed() {
    let computer = two_cards_without_their_field();
    // The unchanged card owes a write because the field is created again.
    computer.next("GET", "/issues/1", answer(422, "Validation Failed"));
    computer.round();
    insta::assert_snapshot!(status(&computer, "first-card"), @"");
    computer.round();
    insta::assert_snapshot!(status(&computer, "first-card"), @"active");
    insta::assert_snapshot!(status(&computer, "second-card"), @"held");
}

#[test]
fn a_card_github_cannot_find_waits_for_a_sweep_or_a_change_of_the_card() {
    let computer = Computer::new(EVERY_TYPE);
    let unresolved = |unresolved: bool| {
        for issue in [1, 2] {
            computer
                .github()
                .set_issue_unresolved(REPOSITORY, issue, unresolved)
                .unwrap();
        }
    };
    unresolved(true);
    computer.create("unseen-card", Bug, "GitHub shows it to nobody here.");
    computer.round();
    insta::assert_snapshot!(computer.reflection("unseen-card"), @"GitHub refused the board card: GitHub answered POST /graphql with 200: Could not resolve to a node with the global id of 'I_1013'.");
    computer.create("changing-card", Bug, "Is held later.");
    computer.round();
    computer.idle();

    // The App gets to see both issues. Nothing tells this computer.
    unresolved(false);
    computer.idle();
    computer.hold("changing-card");
    computer.round();
    insta::assert_snapshot!(status(&computer, "changing-card"), @"held");
    insta::assert_snapshot!(status(&computer, "unseen-card"), @"");

    computer.sweep();
    insta::assert_snapshot!(status(&computer, "unseen-card"), @"active");
    insta::assert_snapshot!(computer.reflection("unseen-card"), @"reflected");
    computer.idle();
}

#[test]
fn setup_failure_after_field_recreation_leaves_every_card_owed() {
    let computer = two_cards_without_their_field();
    computer
        .github()
        .remove_project_view("fixture", 1, "Board")
        .unwrap();
    computer.next("POST", VIEWS, answer(503, "Service unavailable"));
    computer.failing_round();
    insta::assert_snapshot!(status(&computer, "first-card"), @"");
    computer.round();
    insta::assert_snapshot!(status(&computer, "first-card"), @"active");
    insta::assert_snapshot!(status(&computer, "second-card"), @"held");
}

#[test]
fn cockpit_setup_failure_keeps_issue_reflection_and_retries_without_duplicate_views() {
    let computer = Computer::new(EVERY_TYPE);
    computer.next("POST", VIEWS, answer(401, "Bad credentials"));
    computer.create("retry-views", Bug, "Keep the cockpit retryable.");
    insta::assert_snapshot!(computer.failing_round(), @"cockpit setup pending: GitHub: GitHub refused the credentials (401)");
    let github = computer.github();
    assert_eq!(github.artifacts(REPOSITORY, 1).unwrap().len(), 1);
    assert_eq!(views(&computer), Vec::<Value>::new());
    insta::assert_snapshot!(computer.reflection("retry-views"), @"GitHub: GitHub refused the credentials (401)");

    computer.round();
    assert_eq!(views(&computer), owned_views());
    insta::assert_snapshot!(computer.reflection("retry-views"), @"reflected");
}

#[test]
fn cockpit_refused_fields_lookup_keeps_issue_reflection_and_recovers_without_duplicates() {
    let computer = Computer::new(EVERY_TYPE);
    computer.next("GET", FIELDS, answer(403, "Forbidden"));
    computer.create("retry-fields", Bug, "Keep the lookup retryable.");
    computer.failing_round();
    assert_eq!(computer.github().artifacts(REPOSITORY, 1).unwrap().len(), 1);
    let refused = computer.github().requests().unwrap();
    assert_eq!(view_calls(&refused), (1, 0), "no view is created blindly");

    computer.round();
    assert_eq!(views(&computer), owned_views());
}

#[test]
fn cockpit_view_creation_meets_wire_budget_across_idle_repair_and_paginated_fields() {
    let computer = Computer::new(EVERY_TYPE);
    let github = computer.github();
    computer.create("budget-one", Change, "First card.");
    assert_eq!(view_calls(&computer.sweep()), (1, 2), "both views");
    computer.idle();
    let before = github.requests().unwrap().len();
    computer
        .work()
        .list(computer.project(), Selection::Active)
        .unwrap();
    assert_eq!(github.requests().unwrap().len(), before, "a listing");
    computer.create("budget-two", Change, "Second card.");
    assert_eq!(view_calls(&computer.round()), (0, 0), "a card alone");

    github
        .remove_project_view("fixture", 1, "Needs you")
        .unwrap();
    computer.hold("budget-one");
    assert_eq!(view_calls(&computer.round()), (1, 1), "one missing view");

    // Two owed cards, both views missing and a field list of two pages.
    github.remove_project_view("fixture", 1, "Board").unwrap();
    github
        .remove_project_view("fixture", 1, "Needs you")
        .unwrap();
    github
        .set_project_rest_fields_page_size("fixture", 1, Some(1))
        .unwrap();
    computer.update(
        "budget-one",
        UpdateRequest {
            hold_needs_human: Some(false),
            ..Default::default()
        },
    );
    computer.hold("budget-two");
    computer.charged();
    let requests = computer.round();
    assert_eq!(view_calls(&requests), (2, 2), "one read per page");
    assert_eq!(views(&computer), owned_views());
    let charged = computer.charged();
    assert!(charged.contains_key("work.board"), "{charged:?}");
    assert_eq!(
        charged.values().sum::<u64>(),
        requests.iter().filter(|r| r.status != 304).count() as u64,
        "every charged call is recorded, each page's read among them"
    );
    assert!(!card(&computer, 1, "budget-one").contains_key("Needs you"));
    assert!(card(&computer, 1, "budget-two").contains_key("Needs you"));
}

#[test]
fn cockpit_setup_finds_owned_views_after_a_full_page_of_user_views() {
    let computer = Computer::new(EVERY_TYPE);
    let github = computer.github();
    github
        .add_project_field(
            "fixture",
            1,
            "Record status",
            Some(&["active", "iceboxed", "held", "delivered", "withdrawn"]),
        )
        .unwrap();
    for number in 0..105 {
        let name = format!("User view {number}");
        github
            .seed_project_view("fixture", 1, &name, "table", "label:mine", &[])
            .unwrap();
    }
    github
        .seed_project_view("fixture", 1, "Board", "board", "", &["Record status"])
        .unwrap();
    github
        .seed_project_view("fixture", 1, "Needs you", "table", "needs-you:Yes", &[])
        .unwrap();
    let before = github.project_views("fixture", 1).unwrap();
    computer.create("many-views", Bug, "Keep every view.");
    computer.sweep();
    assert_eq!(github.project_views("fixture", 1).unwrap(), before);
}

#[test]
fn cockpit_repair_failure_stays_pending_for_an_already_reflected_item() {
    let computer = Computer::new(EVERY_TYPE);
    let github = computer.github();
    computer.create("reflected-cockpit", Bug, "Owes its card.");
    computer.create("settled-cockpit", Bug, "Owes nothing.");
    computer.sweep();
    let settled = computer.issue("settled-cockpit")["node_id"].clone();
    github
        .move_card(
            "fixture",
            1,
            settled.as_str().unwrap(),
            "Record status",
            "iceboxed",
        )
        .unwrap();
    github.remove_project_view("fixture", 1, "Board").unwrap();
    computer.hold("reflected-cockpit");
    computer.next("POST", VIEWS, answer(503, "Service unavailable"));
    computer.failing_round();
    insta::assert_snapshot!(computer.reflection("reflected-cockpit"), @"GitHub is unreachable");
    insta::assert_snapshot!(computer.reflection("settled-cockpit"), @"reflected");

    // The failure is retried and cleared; a card moved by hand is left alone.
    computer.round();
    insta::assert_snapshot!(computer.reflection("reflected-cockpit"), @"reflected");
    assert_eq!(views(&computer), owned_views());
    insta::assert_snapshot!(status(&computer, "settled-cockpit"), @"iceboxed");
}

#[test]
fn an_empty_projects_cockpit_failure_is_a_project_reflection_failure() {
    let computer = Computer::new(EVERY_TYPE);
    let github = computer.github();
    github
        .add_project_field("fixture", 1, "User field", Some(&["theirs"]))
        .unwrap();
    github
        .seed_project_view("fixture", 1, "My view", "table", "label:mine", &[])
        .unwrap();
    github
        .seed_project_workflow(
            "fixture",
            1,
            json!({"id": "workflow-1", "enabled": true, "name": "Auto-close"}),
        )
        .unwrap();
    let theirs = || {
        (
            github.project_field_details("fixture", 1).unwrap()[0].clone(),
            github
                .project_views("fixture", 1)
                .unwrap()
                .into_iter()
                .find(|view| view["name"] == "My view"),
            github.project_workflows("fixture", 1).unwrap(),
        )
    };
    let before = theirs();
    let mine = json!(["My view", "table", "label:mine", [], []]);
    computer.next("POST", VIEWS, answer(503, "Service unavailable"));
    insta::assert_snapshot!(computer.failing_round(), @"cockpit setup pending: GitHub: GitHub answered POST /orgs/fixture/projectsV2/1/views with 503: Service unavailable");
    assert_eq!(views(&computer), vec![mine.clone()]);

    computer.round();
    let mut expected = owned_views();
    expected.insert(1, mine);
    assert_eq!(views(&computer), expected);
    insta::assert_debug_snapshot!(github.project_fields("fixture", 1).unwrap(), @r#"
    [
        (
            "User field",
            [
                "theirs",
            ],
        ),
        (
            "Record status",
            [
                "active",
                "iceboxed",
                "held",
                "delivered",
                "withdrawn",
            ],
        ),
        (
            "Needs you",
            [
                "Yes",
            ],
        ),
    ]
    "#);
    assert_eq!(theirs(), before);
    assert!(github.issues(REPOSITORY).unwrap().is_empty());
}
