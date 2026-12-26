//! `project/instrukt/spec/feature/work/dependencies-and-holds`:
//! prerequisites recorded for a delivery, and dispatch holds with an
//! inspectable reason.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use crate::fixtures::flavor;
use crate::fixtures::runtime;
use crate::fixtures::work as support;
use crate::fixtures::workflow;
use std::collections::BTreeMap;
use std::path::Path;

use flavor::{Tracked, change};
use runtime::FakeT3;
use support::{Project, redact};
use workflow::Crew;

// spec: project/instrukt/spec/feature/work/dependencies-and-holds UC-DH1
#[test]
fn a_dependent_delivery_retains_its_prerequisites_and_refuses_a_cycle() {
    let crew = Crew::new();
    let project = &crew.project;
    project.create("parser-depth", "change", "Track list depth in the parser.");
    project.create("renderer-depth", "change", "Render lists at their depth.");
    project.create(
        "nested-lists",
        "feature",
        "Keep the depth of nested lists when parsing Markdown.",
    );

    let recorded = project.ok([
        "update",
        "nested-lists",
        "--after",
        "parser-depth,renderer-depth",
    ]);
    let shown = project.ok(["show", "nested-lists"]);
    let listed = project.ok(["list"]);

    insta::assert_snapshot!(
        "prerequisites",
        redact(&format!("{recorded}---\n{shown}---\n{listed}"))
    );

    project.create("lexer-depth", "change", "Count list depth in the lexer.");
    project.ok(["update", "parser-depth", "--after", "lexer-depth"]);

    let refused = refused_unchanged(project, "lexer-depth", &["--after", "nested-lists"]);

    insta::assert_snapshot!("indirect-cycle", refused);

    let parent = project.ok(["show", "parser-depth"]);
    let refused = refused_unchanged(project, "nested-lists", &["--group", "parser-depth"]);
    assert_eq!(project.ok(["show", "parser-depth"]), parent);

    insta::assert_snapshot!("grouping-cycle", refused);
}

/// Runs a change that must be refused; returns what it said, and the
/// todo's record before and after, which must be equal.
fn refused_unchanged(project: &Project, slug: &str, change: &[&str]) -> String {
    let before = project.ok(["show", slug]);
    let mut args = vec!["update", slug];
    args.extend_from_slice(change);
    let refusal = project.todo(&args).failure();
    let after = project.ok(["show", slug]);
    assert_eq!(
        after, before,
        "the refused change left the record as it was"
    );
    // What the developer is told; diagnostics carry the real time.
    String::from_utf8_lossy(&refusal.get_output().stderr)
        .lines()
        .filter(|line| line.starts_with("instrukt: "))
        .collect::<Vec<_>>()
        .join("\n")
}

// spec: project/instrukt/spec/feature/work/dependencies-and-holds UC-DH2
#[test]
fn a_held_todo_shows_why_it_waits_and_keeps_its_recorded_work() {
    let project = Project::new();
    project.create(
        "nested-lists",
        "feature",
        "Keep the depth of nested lists when parsing Markdown.",
    );
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "prd",
        "Lists keep their depth through parse and render.",
    ]);

    let held = project.ok([
        "update",
        "nested-lists",
        "--hold",
        "--reason",
        "waiting for the renderer rewrite to land",
        "--needs-human",
        "false",
    ]);
    let shown = project.ok(["show", "nested-lists"]);

    insta::assert_snapshot!("held", redact(&format!("{held}---\n{shown}")));

    let refused = refused_unchanged(
        &project,
        "nested-lists",
        &[
            "--hold",
            "--reason",
            "restating why it waits on the renderer rewrite",
            "--needs-human",
            "false",
        ],
    );
    insta::assert_snapshot!("second-hold-refused", refused);
}

/// The time a `todo show` line beginning with `prefix` ends its field
/// with: `created: <time> by …` or `hold: … (manual, by …, <time>)`.
fn shown_time<'a>(shown: &'a str, prefix: &str) -> &'a str {
    let line = shown
        .lines()
        .find_map(|line| line.strip_prefix(prefix))
        .unwrap();
    match prefix {
        "created: " => line.split(" by ").next().unwrap(),
        _ => line.rsplit(", ").next().unwrap().trim_end_matches(')'),
    }
}

/// Runs a filing that must be refused; returns what the developer is told:
/// work's refusal line, or the argument error before clap's usage text.
fn refused_creation(project: &Project, filing: &[&str]) -> String {
    let mut args = vec![
        "create",
        "renderer-rollout",
        "Render nested lists with the new renderer.",
        "--kind",
        "change",
        "--approved",
    ];
    args.extend_from_slice(filing);
    let refusal = project.todo(&args).failure();
    String::from_utf8_lossy(&refusal.get_output().stderr)
        .lines()
        .take_while(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

// spec: project/instrukt/spec/feature/work/dependencies-and-holds UC-DH7
#[test]
fn converged_work_filed_on_hold_waits_from_its_first_revision_and_a_refused_filing_records_nothing()
{
    let project = Project::new();

    let created = project.ok([
        "create",
        "nested-lists",
        "Keep the depth of nested lists when parsing Markdown.",
        "--kind",
        "feature",
        "--approved",
        "--hold",
        "--reason",
        "waiting for the renderer binary to roll out",
        "--needs-human",
        "false",
    ]);
    let shown = project.ok(["show", "nested-lists"]);
    let listed = project.ok(["list"]);
    assert_eq!(
        shown_time(&shown, "hold: "),
        shown_time(&shown, "created: "),
        "the creating change placed the hold"
    );

    let refused = [
        refused_creation(
            &project,
            &["--hold", "--reason", "   ", "--needs-human", "false"],
        ),
        refused_creation(
            &project,
            &[
                "--hold",
                "--reason",
                "waiting for the rollout",
                "--needs-human",
                "false",
                "--icebox",
            ],
        ),
        refused_creation(&project, &["--hold"]),
    ]
    .join("\n---\n");
    let active = project.ok(["list"]);
    let iceboxed = project.ok(["list", "--iceboxed"]);

    insta::assert_snapshot!(
        "held-at-creation",
        redact(&format!("{created}---\n{shown}---\n{listed}"))
    );
    insta::assert_snapshot!(
        "held-at-creation-refused",
        redact(&format!("{refused}\n---\n{active}---\n{iceboxed}"))
    );
}

/// Planned documentation of `list-depth` in the project's working tree: a
/// new snippet it delivers, a planned block in a live snippet, and that
/// snippet's next version as a companion; beside it, a snippet another
/// todo delivers.
const LIST_DEPTH_DOCS: [(&str, &str); 4] = [
    (
        "docs/project/spec/feature/depth.md",
        "---\ndescription: List depth.\ndelivered_by: [list-depth]\n---\n\n# Depth — Spec\n\nLists keep their depth.\n",
    ),
    (
        "docs/project/spec/feature/lists.md",
        "---\ndescription: Lists.\n---\n\n# Lists — Spec\n\nThe current lists.\n\n<!-- planned:list-depth -->\nDepth everywhere.\n<!-- /planned:list-depth -->\n",
    ),
    (
        "docs/project/spec/feature/lists.list-depth.md",
        "---\ndescription: Lists.\n---\n\n# Lists — Spec\n\nThe lists as list-depth delivers them.\n",
    ),
    (
        "docs/project/spec/feature/renderer.md",
        "---\ndescription: Rendering.\ndelivered_by: [renderer]\n---\n\n# Renderer — Spec\n\nRendered at depth.\n",
    ),
];

/// Writes `list-depth`'s planned documentation into `project`'s working
/// tree, commits it, and files `list-depth`.
fn plan_list_depth(project: &Project) {
    for (path, text) in LIST_DEPTH_DOCS {
        project.repo.write(path, text);
    }
    project.repo.commit("plan list-depth's documentation");
    project.create(
        "list-depth",
        "feature",
        "Lists keep their depth everywhere.",
    );
}

/// A crew project whose todo `list-depth` has planned documentation not
/// yet delivered.
fn todo_with_planned_documentation() -> Crew {
    let crew = Crew::new();
    plan_list_depth(&crew.project);
    crew
}

/// Every file below `dir`, by path relative to it, with its text.
fn files_below(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let relative = path.strip_prefix(root).unwrap().display().to_string();
                out.insert(relative, std::fs::read_to_string(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Documentation files as one text.
fn rendered(files: &BTreeMap<String, String>) -> String {
    files
        .iter()
        .map(|(path, text)| format!("== {path}\n{text}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a failed command told the developer, its temporary paths named
/// `[TMP]` and an atomic write's random scratch name `.tmp<name>`.
fn told(project: &Project, assert: &assert_cmd::assert::Assert) -> String {
    let base = project.env.home().parent().unwrap().display().to_string();
    let text = String::from_utf8_lossy(&assert.get_output().stderr)
        .lines()
        .filter(|line| line.starts_with("instrukt: "))
        .collect::<Vec<_>>()
        .join("\n")
        .replace(&base, "[TMP]");
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("/.tmp") {
        out.push_str(&rest[..at]);
        out.push_str("/.tmp<name>");
        rest = rest[at + "/.tmp".len()..].trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    }
    out.push_str(rest);
    out
}

/// `instrukt todo create nested-lists … --group list-depth`.
fn file_nested_lists(project: &Project) -> assert_cmd::assert::Assert {
    project.todo([
        "create",
        "nested-lists",
        "Keep the depth of nested lists when parsing Markdown.",
        "--kind",
        "change",
        "--approved",
        "--group",
        "list-depth",
    ])
}

// spec: project/instrukt/spec/feature/work/dependencies-and-holds UC-DH3
#[test]
fn grouping_moves_pending_documentation_only_when_filing_succeeds() {
    let crew = todo_with_planned_documentation();
    let project = &crew.project;

    // The new work waits on the renderer, which waits on list-depth: as
    // its group, list-depth would wait on itself.
    project.create("renderer", "change", "Render lists at their depth.");
    project.ok(["update", "renderer", "--after", "list-depth"]);
    let documentation = files_below(&project.repo.path().join("docs"));
    let record = project.ok(["show", "list-depth"]);

    let refusal = project
        .todo([
            "create",
            "nested-lists",
            "Keep the depth of nested lists when parsing Markdown.",
            "--kind",
            "change",
            "--approved",
            "--after",
            "renderer",
            "--group",
            "list-depth",
        ])
        .failure();

    assert_eq!(
        files_below(&project.repo.path().join("docs")),
        documentation,
        "the documentation still belongs to list-depth"
    );
    assert_eq!(project.ok(["show", "list-depth"]), record);
    project.todo(["show", "nested-lists"]).failure();
    insta::assert_snapshot!("refused-filing-cycle", told(project, &refusal));

    let filed = support::stdout(&file_nested_lists(project).success());
    let docs = files_below(&project.repo.path().join("docs"));

    insta::assert_snapshot!(
        "documentation-moved-to-the-first-child",
        redact(&format!("{filed}---\n{}", rendered(&docs)))
    );
}

/// Files `nested-lists` under `list-depth`, which must be refused; returns
/// what the developer was told, after checking that the documentation
/// below `docs` and `list-depth`'s record are as they were and that no
/// `nested-lists` was filed.
fn refused_filing(project: &Project, docs: &Path) -> String {
    let documentation = files_below(docs);
    let record = project.ok(["show", "list-depth"]);

    let refusal = file_nested_lists(project).failure();

    assert_eq!(
        files_below(docs),
        documentation,
        "the documentation still belongs to list-depth"
    );
    assert_eq!(
        project.ok(["show", "list-depth"]),
        record,
        "list-depth's record is as it was"
    );
    project.todo(["show", "nested-lists"]).failure();
    told(project, &refusal)
}

#[test]
fn a_filing_under_a_todo_whose_implementation_has_started_is_refused_naming_why() {
    let project = Project::new();
    plan_list_depth(&project);
    project.ok([
        "artifacts",
        "write",
        "list-depth",
        "prd",
        "Track list depth.",
    ]);
    project.ok([
        "artifacts",
        "write",
        "list-depth",
        "prd-review-findings",
        "Approved.",
    ]);
    project.ok_as(
        "prd-reviewer-1",
        [
            "stamp",
            "list-depth",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );
    project.ok(["stamp", "list-depth", "--prd-approved", "--by", "human"]);
    project.ok([
        "artifacts",
        "write",
        "list-depth",
        "implementation-plan",
        "Track list depth.",
    ]);
    project.ok(["stamp", "list-depth", "--build-started"]);

    let refusal = refused_filing(&project, &project.repo.path().join("docs"));

    insta::assert_snapshot!("refused-filing-undetermined-preparation", refusal);
}

#[test]
fn a_documentation_move_that_fails_part_way_leaves_everything_with_the_original_todo() {
    let crew = todo_with_planned_documentation();
    let project = &crew.project;
    // A later planned snippet sits in a directory nothing can be written
    // to: the move fails after the earlier files have moved.
    project.repo.write(
        "docs/project/spec/locked/late.md",
        "---\ndescription: Late.\ndelivered_by: [list-depth]\n---\n\n# Late — Spec\n\nLast.\n",
    );
    project.repo.commit("plan a late snippet");
    let locked = project.repo.path().join("docs/project/spec/locked");
    set_mode(&locked, 0o555);

    let refusal = refused_filing(project, &project.repo.path().join("docs"));

    set_mode(&locked, 0o755);
    insta::assert_snapshot!("failed-filing-part-way", refusal);
}

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// The runner starts `slug`'s orchestrator, which then releases its claim
/// from its worktree to wait; returns its native id and worktree.
fn released_orchestrator(p: &Tracked, fake: &FakeT3, slug: &str) -> (String, std::path::PathBuf) {
    let native = fake.native_id("s1");
    let worktree = fake.worktree("s1");
    p.env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", &native)
        .args(["todo", "update", slug, "--unclaim"])
        .assert()
        .success();
    (native, worktree)
}

// spec: project/instrukt/spec/feature/work/dependencies-and-holds UC-DH4
#[test]
fn an_orchestrator_approved_in_its_own_conversation_continues_there() {
    let p = Tracked::new(true);
    change(&p, "parser");
    p.tick();
    let fake = FakeT3::create(&p.env);
    p.todo(["artifacts", "write", "parser", "prd", "Keep parser depth."]);
    p.todo([
        "artifacts",
        "write",
        "parser",
        "prd-review-findings",
        "Approve current requirements.",
    ]);
    p.todo_as(
        "prd-reviewer-1",
        [
            "stamp",
            "parser",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );
    let (native, worktree) = released_orchestrator(&p, &fake, "parser");
    // The developer approves in the orchestrator's own conversation.
    p.env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", &native)
        .args(["todo", "stamp", "parser", "--prd-approved", "--by", "human"])
        .assert()
        .success();
    let approved = fake.message_count("s1");
    p.env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", &native)
        .args(["todo", "work", "parser"])
        .assert()
        .success();
    p.tick();
    // Conversations, and inputs the runner sent after the approval,
    // checked together.
    assert_eq!(
        (fake.threads().len(), fake.message_count("s1") - approved),
        (1, 0),
        "{}",
        fake.messages("s1")
    );
    // The claim is held by the orchestrator's session under its one
    // recorded assignment and worktree.
    insta::assert_snapshot!(
        "approved-orchestrator-resumed",
        support::redact(&p.todo(["show", "parser"]))
    );
}

// spec: project/instrukt/spec/feature/work/dependencies-and-holds UC-DH5
#[test]
fn a_resuming_orchestrator_takes_over_the_runners_pickup_of_its_todo() {
    let p = Tracked::new(true);
    change(&p, "parser");
    p.tick();
    let fake = FakeT3::create(&p.env);
    let (native, worktree) = released_orchestrator(&p, &fake, "parser");
    // The runner claims the todo, but its wake of the conversation stops
    // before anything reaches it: T3 cannot report the thread's state.
    fake.flag("show-failure", true);
    p.tick();
    fake.flag("show-failure", false);
    // The runner's claim on this computer, given to no conversation yet.
    insta::assert_snapshot!(
        "runner-pickup-unassigned",
        support::redact(&p.todo(["show", "parser"]))
    );
    let waiting = fake.message_count("s1");
    p.env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", &native)
        .args(["todo", "work", "parser"])
        .assert()
        .success();
    p.tick();
    p.tick();
    // Conversations, and inputs the runner sent after the takeover,
    // checked together.
    assert_eq!(
        (fake.threads().len(), fake.message_count("s1") - waiting),
        (1, 0),
        "{}",
        fake.messages("s1")
    );
    // The claim is held by the orchestrator's session under its one
    // recorded assignment.
    insta::assert_snapshot!(
        "runner-pickup-taken-over",
        support::redact(&p.todo(["show", "parser"]))
    );
}

// spec: project/instrukt/spec/feature/work/dependencies-and-holds UC-DH6
#[test]
fn only_the_recorded_orchestrator_resumes_without_placement_evidence() {
    let p = Tracked::new(true);
    change(&p, "parser");
    p.tick();
    let fake = FakeT3::create(&p.env);
    let (_, worktree) = released_orchestrator(&p, &fake, "parser");
    // Another conversation, placed in the retained todo worktree as T3
    // records a thread started in an existing worktree.
    let start = p
        .env
        .command(std::path::Path::new("t3"), p.repo.path())
        .args([
            "thread",
            "start",
            "--title",
            "todo-owner · parser",
            "--",
            p.repo.path().to_str().unwrap(),
            "Developer picks the parser up.",
        ])
        .output()
        .unwrap();
    assert!(start.status.success());
    let second = String::from_utf8(start.stdout).unwrap().trim().to_owned();
    let branch = p.env.git(&worktree, ["branch", "--show-current"]);
    fake.change(&second, "worktreePath", worktree.to_str().unwrap().into());
    fake.change(&second, "branch", branch.into());
    let before = p.todo(["show", "parser"]);
    p.env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", &second)
        .args(["todo", "work", "parser"])
        .assert()
        .failure();
    assert_eq!(before, p.todo(["show", "parser"]));
}

// spec: project/instrukt/spec/feature/work/dependencies-and-holds UC-DH8
#[test]
fn finishing_the_last_piece_completes_nested_groups() {
    let crew = Crew::new();
    let project = &crew.project;
    let head = project.env.git(project.repo.path(), ["rev-parse", "HEAD"]);

    project.create("outer-group", "change", "Coordinate the nested work.");
    project.ok([
        "create",
        "inner-group",
        "Hold the inner pieces.",
        "--kind",
        "change",
        "--approved",
        "--group",
        "outer-group",
    ]);
    project.ok([
        "create",
        "piece-done",
        "First inner piece.",
        "--kind",
        "change",
        "--approved",
        "--group",
        "inner-group",
    ]);
    project.ok([
        "create",
        "piece-last",
        "Last inner piece.",
        "--kind",
        "change",
        "--approved",
        "--group",
        "inner-group",
    ]);
    project.ok([
        "create",
        "downstream",
        "Waits on the outer group.",
        "--kind",
        "change",
        "--approved",
        "--after",
        "outer-group",
    ]);
    project.create("stray", "change", "Unrelated active work.");

    let show_json = |addr: &str| -> serde_json::Value {
        serde_json::from_str(&project.ok(["show", "--json", addr])).unwrap()
    };
    let outer_id = show_json("outer-group")["record"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let inner_id = show_json("inner-group")["record"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let piece_last_id = show_json("piece-last")["record"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let outer_addr = format!("outer-group@{}", &outer_id[..8]);
    let inner_addr = format!("inner-group@{}", &inner_id[..8]);
    let piece_last_addr = format!("piece-last@{}", &piece_last_id[..8]);

    // Deliver the first piece; both groups stay open and downstream stays blocked.
    project.ok(["deliver", "piece-done", "--commit", &head]);
    let downstream_before = show_json("downstream");
    assert_eq!(
        downstream_before["ledger"]["prerequisites_satisfied"],
        false
    );
    let prereqs_before: BTreeMap<String, String> = downstream_before["ledger"]["prerequisites"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["slug"].as_str().unwrap().to_owned(),
                p["standing"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        prereqs_before,
        BTreeMap::from([
            ("piece-done".to_owned(), "delivered".to_owned()),
            ("piece-last".to_owned(), "undelivered".to_owned()),
        ])
    );

    // Deliver the last piece (before any runner tick): both nested groups leave
    // active work and join delivered history alongside their children.
    project.ok(["deliver", "piece-last", "--commit", &head]);

    let active_after = project.ok(["list"]);
    let delivered_after = project.ok(["list", "--delivered"]);
    insta::assert_snapshot!(
        redact(&format!("{active_after}---\n{delivered_after}")),
        @r"
    downstream · change · active · reflection pending
    stray · change · active · reflection pending
    ---
    outer-group · change · delivered · reflection pending
    inner-group · change · delivered · reflection pending
    piece-done · change · delivered · reflection pending
    piece-last · change · delivered · reflection pending
    "
    );

    let outer_json = show_json(&outer_addr);
    let inner_json = show_json(&inner_addr);
    assert_eq!(outer_json["record"]["status"], "delivered");
    assert_eq!(inner_json["record"]["status"], "delivered");
    assert!(outer_json["ledger"]["delivery_commit"].is_null());
    assert!(inner_json["ledger"]["delivery_commit"].is_null());

    // Exact retained records preserve group and child membership evidence.
    let outer_show = project.ok(["show", &outer_addr]);
    let inner_show = project.ok(["show", &inner_addr]);
    let piece_last_show = project.ok(["show", &piece_last_addr]);

    // Work waiting on the outer group sees its prerequisite delivered immediately.
    let downstream_after = show_json("downstream");
    assert_eq!(downstream_after["ledger"]["prerequisites_satisfied"], true);
    assert_eq!(
        downstream_after["ledger"]["prerequisites"],
        serde_json::json!([{"slug": "outer-group", "standing": "delivered"}])
    );

    // Refusing both new filing and moving existing work into the completed group
    // leaves the completed group and existing work intact.
    let stray_before = project.ok(["show", "stray"]);
    let file_refused = project
        .todo([
            "create",
            "extra-piece",
            "Should not attach to completed group.",
            "--kind",
            "change",
            "--approved",
            "--group",
            "outer-group",
        ])
        .failure();
    project.todo(["show", "extra-piece"]).failure();
    assert_eq!(project.ok(["show", &outer_addr]), outer_show);

    let move_refused = refused_unchanged(project, "stray", &["--group", "outer-group"]);
    assert_eq!(project.ok(["show", "stray"]), stray_before);
    assert_eq!(project.ok(["show", &outer_addr]), outer_show);

    // Reusing the completed group's slug for new active work preserves
    // downstream's satisfied prerequisite on the original group identity.
    project.create(
        "outer-group",
        "change",
        "Fresh unrelated work reusing the slug.",
    );
    let downstream_reused = show_json("downstream");
    assert_eq!(downstream_reused["ledger"]["prerequisites_satisfied"], true);
    assert_eq!(
        downstream_reused["ledger"]["prerequisites"],
        serde_json::json!([{"slug": "outer-group", "standing": "delivered"}])
    );

    insta::assert_snapshot!(
        redact(&format!(
            "{outer_show}---\n{inner_show}---\n{piece_last_show}---\n{}\n---\n{move_refused}",
            told(project, &file_refused)
        )),
        @r"
    outer-group · change · delivered
    identity: <id 1>
    record status: delivered
    created: <time> by session t3:lead-1
    revision: 3
    intent:
      Coordinate the nested work.
    reflection: pending: not yet reflected
    claim: not held
    hold: none
    children: inner-group
    artifacts:
      input (1 version)
        <digest 1> by session t3:lead-1 at <time>
    stamps:
      none
    ---
    inner-group · change · delivered
    identity: <id 2>
    record status: delivered
    created: <time> by session t3:lead-1
    revision: 3
    intent:
      Hold the inner pieces.
    reflection: pending: not yet reflected
    claim: not held
    hold: none
    group: outer-group
    children: piece-done, piece-last
    artifacts:
      input (1 version)
        <digest 2> by session t3:lead-1 at <time>
    stamps:
      none
    ---
    piece-last · change · delivered
    identity: <id 3>
    record status: delivered
    created: <time> by session t3:lead-1
    revision: 2
    intent:
      Last inner piece.
    reflection: pending: not yet reflected
    claim: not held
    hold: none
    group: inner-group
    delivered: <commit 1> at <time> by session t3:lead-1
    artifacts:
      input (1 version)
        <digest 3> by session t3:lead-1 at <time>
    stamps:
      none
    ---
    instrukt: demo has no todo `outer-group`; list the project's work with `instrukt todo list`
    ---
    instrukt: demo has no todo `outer-group`; list the project's work with `instrukt todo list`
    "
    );
}
