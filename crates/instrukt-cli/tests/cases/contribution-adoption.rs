//! Real-binary CLI integration scenarios for outside contribution adoption,
//! decline, placement, review entry, ancestry enforcement, and delivery
//! (`project/instrukt/spec/feature/work/contribution-adoption`).

use instrukt_core::home::Home;
use instrukt_core::state_db::StateRead;
use instrukt_runner::contributions::parse_offer_marker;

use crate::fixtures::contributions::{ContributionProject, ModelReply, REPOSITORY};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn enqueue_benign_assessment(project: &ContributionProject, recommendation: &str) {
    project
        .model
        .enqueue(ModelReply::Stop(r#"{"verdict":"benign"}"#.into()));
    project
        .model
        .enqueue(ModelReply::Stop(r#"{"verdict":"benign"}"#.into()));
    project.model.enqueue(ModelReply::Stop(
        serde_json::json!({
            "summary": "Implements requested change cleanly.",
            "adoption_safety": "Safe to adopt; touches only src.txt.",
            "judged_requirements": "Problem and verification are clear.",
            "recommendation": recommendation
        })
        .to_string(),
    ));
}

#[derive(Debug)]
struct StoredTodo {
    id: String,
    slug: String,
    kind: String,
}

fn list_stored_todos(
    project: &ContributionProject,
) -> Result<Vec<StoredTodo>, Box<dyn std::error::Error>> {
    let home = Home::at_user_home(project.env.home().to_path_buf());
    let Some(db) = StateRead::open(&home)? else {
        return Ok(Vec::new());
    };
    let mut stmt = db
        .conn()
        .prepare("SELECT id, slug, kind FROM todos WHERE project = 'demo' ORDER BY created_at")?;
    let rows = stmt.query_map([], |r| {
        Ok(StoredTodo {
            id: r.get(0)?,
            slug: r.get(1)?,
            kind: r.get(2)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

// spec: project/instrukt/spec/feature/work/contribution-adoption UC-CA1
#[test]
fn owner_adopts_only_the_current_offer() -> TestResult {
    let mut project = ContributionProject::opted_in(true, 500)?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-alice", "admin")?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "collab-write", "write")?;

    // Open an outside PR authored by a distinct contributor identity.
    let (pr_number, head1) = project.open_outside_pr(
        "contrib-feature",
        &[("src.txt", "baseline line\ncontrib v1\n")],
        "feat: first outside commit",
        "Add outside improvement",
        "## Problem\nFixes an observed gap.\n\n## Verification\nVerified with tests.\n",
        "outsider-dev",
    )?;
    enqueue_benign_assessment(&project, "adopt");

    let t0: jiff::Timestamp = "2026-12-17T12:00:00Z".parse()?;
    project.tick_at(t0);

    let comments0 = project.github.comments(REPOSITORY, pr_number)?;
    assert_eq!(comments0.len(), 1);
    let offer1 = parse_offer_marker(comments0[0]["body"].as_str().ok_or("missing offer1 body")?)
        .ok_or("missing offer1 marker")?;
    assert_eq!(offer1.head_sha, head1);

    // 1. Non-owner collaborator posts `adopt <head1> <offer1>` -> ignored, no todo.
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "collab-write",
        "COLLABORATOR",
        &format!("adopt {head1} {}", offer1.offer_id),
    )?;
    // 2. Owner posts `adopt`, then non-owner edits it -> unauthorized writer set -> ignored.
    let edited_id = project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "owner-alice",
        "OWNER",
        &format!("adopt {head1} {}", offer1.offer_id),
    )?;
    project.github.edit_comment_as(
        REPOSITORY,
        edited_id,
        Some("collab-write"),
        &format!("adopt {head1} {}", offer1.offer_id),
    )?;

    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t1);
    assert!(
        list_stored_todos(&project)?.is_empty(),
        "non-owner or non-owner-edited adopt must create no todo"
    );

    // 3. Contributor pushes newer `head2` while owner tries to adopt stale `head1`/`offer1`.
    let head2 = project.push_replacement_head(
        pr_number,
        "contrib-feature",
        &[("src.txt", "baseline line\ncontrib v2\n")],
        "feat: second outside commit",
        "## Problem\nFixes an observed gap cleanly.\n\n## Verification\nVerified v2 with tests.\n",
    )?;
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "owner-alice",
        "OWNER",
        &format!("adopt {head1} {}", offer1.offer_id),
    )?;
    enqueue_benign_assessment(&project, "adopt");

    let t2 = t1 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t2);
    assert!(
        list_stored_todos(&project)?.is_empty(),
        "stale owner adopt on head1 after head2 push must create no todo"
    );

    // Runner published a fresh offer for `head2`.
    let comments2 = project.github.comments(REPOSITORY, pr_number)?;
    let offer2 = comments2
        .iter()
        .rev()
        .filter_map(|c| c["body"].as_str().and_then(parse_offer_marker))
        .find(|m| m.head_sha == head2)
        .ok_or("expected fresh offer2 for head2")?;
    assert_ne!(offer2.offer_id, offer1.offer_id);

    // 4. Owner posts valid standalone `adopt <head2> <offer2>`.
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "owner-alice",
        "OWNER",
        &format!("adopt {head2} {}", offer2.offer_id),
    )?;

    let t3 = t2 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t3);

    // Verify exactly one adopted `change` todo exists with attributed input and
    // private Git custody pin on `head2`, while the source PR stays open.
    let todos = list_stored_todos(&project)?;
    assert_eq!(
        todos.len(),
        1,
        "expected exactly one adopted todo: {todos:?}"
    );
    let slug = &todos[0].slug;
    assert_eq!(todos[0].kind, "change");
    let todo_id = &todos[0].id;

    // Verify `instrukt todo show <slug>` succeeds and `input` artifact carries
    // attributed intent with PR title, URL, and owner adoption decision.
    let show_run = project.env.run(project.repo.path(), ["todo", "show", slug]);
    assert!(show_run.get_output().status.success());
    let input_run = project.env.run(
        project.repo.path(),
        ["todo", "artifacts", "read", slug, "input"],
    );
    assert!(input_run.get_output().status.success());
    let input_text = String::from_utf8_lossy(&input_run.get_output().stdout);
    assert!(
        input_text.contains("@owner-alice") && input_text.contains("Add outside improvement"),
        "adopted input must carry owner decision and PR title: {input_text}"
    );

    // Check private Git custody pin retains exact `head2`.
    let pin_ref = format!("refs/instrukt/adopted/{todo_id}");
    let pinned_sha = project
        .repo
        .git(["rev-parse", "--verify", &format!("{pin_ref}^{{commit}}")]);
    assert_eq!(
        pinned_sha.trim(),
        head2,
        "private Git pin must point to adopted head2"
    );

    // Check source PR remains open (not closed on adoption).
    let pr_json = project
        .github
        .issue(REPOSITORY, pr_number)?
        .ok_or("source PR missing")?;
    assert_eq!(
        pr_json["state"].as_str(),
        Some("open"),
        "adopted outside PR must remain open until delivery"
    );

    Ok(())
}

// spec: project/instrukt/spec/feature/work/contribution-adoption UC-CA2
#[test]
fn owner_declines_without_creating_work() -> TestResult {
    let mut project = ContributionProject::opted_in(true, 500)?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-alice", "admin")?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-bob", "admin")?;

    let (pr_number, head1) = project.open_outside_pr(
        "contrib-decline",
        &[("src.txt", "baseline line\nunwanted change\n")],
        "feat: decline candidate",
        "Unaligned change",
        "## Problem\nOut of scope.\n\n## Verification\nChecked.\n",
        "outsider-three",
    )?;
    enqueue_benign_assessment(&project, "decline");

    let t0: jiff::Timestamp = "2026-12-17T13:00:00Z".parse()?;
    project.tick_at(t0);

    let comments0 = project.github.comments(REPOSITORY, pr_number)?;
    let offer1 = parse_offer_marker(comments0[0]["body"].as_str().ok_or("missing offer body")?)
        .ok_or("missing offer marker")?;

    // Revoke owner-bob's admin permission before they try to decline -> ignored live.
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-bob", "write")?;
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "owner-bob",
        "COLLABORATOR",
        &format!("decline {head1} {}", offer1.offer_id),
    )?;
    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t1);
    assert!(list_stored_todos(&project)?.is_empty());

    // Confirm not settled yet (settlement row absent).
    let settled_before = {
        let home = Home::at_user_home(project.env.home().to_path_buf());
        let db = StateRead::open(&home)?.ok_or("missing state db")?;
        let count: i64 = db.conn().query_row(
            "SELECT COUNT(*) FROM contribution_settlements WHERE pull_request = ?1",
            [pr_number as i64],
            |r| r.get(0),
        )?;
        count
    };
    assert_eq!(settled_before, 0, "revoked owner must not settle a decline");

    // Active owner-alice declines the current offer -> settles with todo_id IS NULL and zero todos.
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "owner-alice",
        "OWNER",
        &format!("decline {head1} {}", offer1.offer_id),
    )?;
    let t2 = t1 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t2);

    assert!(
        list_stored_todos(&project)?.is_empty(),
        "declining an outside contribution must create no todo"
    );
    let home = Home::at_user_home(project.env.home().to_path_buf());
    let db = StateRead::open(&home)?.ok_or("missing state db")?;
    let (decision, todo_id): (String, Option<String>) = db.conn().query_row(
        "SELECT decision, todo_id FROM contribution_settlements WHERE pull_request = ?1",
        [pr_number as i64],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(decision, "decline");
    assert_eq!(todo_id, None);

    Ok(())
}
