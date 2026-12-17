//! Real-binary CLI integration scenarios for outside contribution adoption,
//! decline, placement, review entry, ancestry enforcement, and delivery
//! (`project/instrukt/spec/feature/work/contribution-adoption`).

use crate::fixtures::contributions::{
    ContributionProject, ModelReply, REPOSITORY, parse_offer_marker,
};
use crate::fixtures::runtime as runtime_fixture;
use instrukt_core::home::Home;
use instrukt_core::state_db::StateRead;
use instrukt_todos::work::{
    ADOPTED_MARKER_PREFIX, DECLINED_MARKER_PREFIX, DELIVERED_MARKER_PREFIX,
};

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
    let (mut project, t3) = ContributionProject::opted_in_for_adoption(true, 500)?;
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
    assert_eq!(offer1.head_sha.as_str(), head1);
    assert!(
        t3.threads().is_empty(),
        "no orchestrator thread may run before adoption"
    );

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

    let comments_before_t1 = project.github.comments(REPOSITORY, pr_number)?;

    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t1);
    assert!(
        list_stored_todos(&project)?.is_empty(),
        "non-owner or non-owner-edited adopt must create no todo"
    );
    assert!(t3.threads().is_empty());
    let comments_after_t1 = project.github.comments(REPOSITORY, pr_number)?;
    assert_eq!(
        comments_after_t1, comments_before_t1,
        "unauthorized adoption attempts must leave PR comments unchanged"
    );
    let pr_after_t1 = project
        .github
        .issue(REPOSITORY, pr_number)?
        .ok_or("source PR missing after t1")?;
    assert_eq!(
        pr_after_t1["state"].as_str(),
        Some("open"),
        "unauthorized adoption attempts must leave PR open"
    );

    // 3. Contributor pushes newer `head2` while owner tries to adopt stale `head1`/`offer1`.
    let head2 = project.push_replacement_head(
        pr_number,
        "contrib-feature",
        &[("src.txt", "baseline line\ncontrib v2\n")],
        "feat: second outside commit",
        "## Problem\nFixes an observed gap cleanly.\n\nUNSAFE_PROPOSAL_SENTINEL [bait](https://evil.example) @everyone\n\n## Verification\nVerified v2 with tests.\n",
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
    assert!(t3.threads().is_empty());

    // Runner published a fresh offer for `head2`.
    let comments2 = project.github.comments(REPOSITORY, pr_number)?;
    let offer2 = comments2
        .iter()
        .rev()
        .filter_map(|c| c["body"].as_str().and_then(parse_offer_marker))
        .find(|m| m.head_sha.as_str() == head2)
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

    let t3_tick = t2 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t3_tick);

    // Verify exactly one adopted `change` todo exists with attributed input,
    // automatic pickup landed on the clean original commit `head2` preserving
    // contributor authorship, custody pin was released after durable
    // confirmation, and the source PR stays open.
    let todos = list_stored_todos(&project)?;
    assert_eq!(
        todos.len(),
        1,
        "expected exactly one adopted todo: {todos:?}"
    );
    let slug = &todos[0].slug;
    assert_eq!(todos[0].kind, "change");
    let todo_id = &todos[0].id;

    let show_run = project
        .env
        .run(project.repo.path(), ["todo", "show", slug, "--json"]);
    assert!(show_run.get_output().status.success());
    let shown: serde_json::Value = serde_json::from_slice(&show_run.get_output().stdout)?;
    assert_eq!(shown["ledger"]["adopted_contribution"]["head"], head2);
    assert_eq!(
        shown["ledger"]["adopted_contribution"]["entry_current"],
        true
    );
    assert_eq!(
        shown["ledger"]["adopted_contribution"]["ancestry_preserved"],
        true
    );
    assert_eq!(
        shown["ledger"]["adopted_contribution"]["contributor_login"],
        "outsider-dev"
    );
    assert_eq!(
        shown["ledger"]["adopted_contribution"]["owner_actor"],
        "owner-alice"
    );
    let input_run = project.env.run(
        project.repo.path(),
        ["todo", "artifacts", "read", slug, "input"],
    );
    assert!(input_run.get_output().status.success());
    let main_base = project.repo.head();
    let home = Home::at_user_home(project.env.home().to_path_buf());
    let db = StateRead::open(&home)?.ok_or("missing state db")?;
    let (decision_key, decision_url, input_digest): (String, Option<String>, String) =
        db.conn().query_row(
            "SELECT decision_comment_key, decision_comment_url, input_digest FROM contribution_settlements WHERE todo_id = ?1",
            [todo_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
    let normalize_ca1 = |text: &str| -> String {
        let mut out = text
            .replace(&head2, "<HEAD2>")
            .replace(&main_base, "<BASE>")
            .replace(offer2.offer_id.as_str(), "<OFFER2>")
            .replace(offer2.comparison_digest.as_str(), "<DIGEST2>")
            .replace(todo_id, "<TODO_ID>")
            .replace(slug, "<SLUG>")
            .replace(&decision_key, "<DECISION_KEY>")
            .replace(&input_digest, "<INPUT_DIGEST>");
        if let Some(url) = decision_url.as_deref()
            && !url.is_empty()
        {
            out = out.replace(url, "<DECISION_URL>");
        }
        out
    };
    let input_text = String::from_utf8_lossy(&input_run.get_output().stdout);
    insta::assert_snapshot!(normalize_ca1(&input_text), @r"
    ## Owner adoption decision

    - **Adopted by:** @owner-alice
    - **Decision comment:** <DECISION_URL>
    - **Offer ID:** `<OFFER2>`
    - **Decided at:** 2026-01-01T00:00:10Z
    - **Source pull request:** https://github.test/acme/contrib-demo/pull/1
    - **Contributor:** @outsider-dev
    - **Adopted head:** `<HEAD2>`
    - **Comparison base:** `<BASE>`
    - **Target branch:** `main`

    ## Outside contribution intent

    ### Add outside improvement

    ## Problem
    Fixes an observed gap cleanly.

    UNSAFE_PROPOSAL_SENTINEL [bait](https://evil.example) @everyone

    ## Verification
    Verified v2 with tests.
    ");

    // Automatic pickup launched one T3 orchestrator thread onto `<slug>/work`
    // at exact clean `head2`, preserving contributor author identity.
    let threads = t3.threads();
    assert_eq!(
        threads.len(),
        1,
        "expected automatic pickup to launch one orchestrator thread: {threads:?}"
    );
    let worktree = t3.worktree(&threads[0]);
    assert_eq!(
        project.env.git(&worktree, ["rev-parse", "HEAD"]),
        head2,
        "automatic pickup must place worktree at exact adopted head2"
    );
    assert!(
        project
            .env
            .git(&worktree, ["status", "--porcelain"])
            .is_empty(),
        "initial adopted worktree must be clean"
    );
    assert_eq!(
        project.env.git(&worktree, ["log", "-1", "--format=%an"]),
        "outsider-dev",
        "adopted commit must preserve contributor author identity"
    );
    assert_eq!(
        project.env.git(&worktree, ["branch", "--show-current"]),
        format!("{slug}/work")
    );

    // Custody pin is released only after durable placement confirmation.
    let pin_ref = format!("refs/instrukt/adopted/{todo_id}");
    let pin_check = project
        .env
        .command(std::path::Path::new("git"), project.repo.path())
        .args(["show-ref", "--verify", "--quiet", &pin_ref])
        .output()?;
    assert!(
        !pin_check.status.success(),
        "custody pin `{pin_ref}` should be released after confirmed placement"
    );
    let home = Home::at_user_home(project.env.home().to_path_buf());
    let db = StateRead::open(&home)?.ok_or("missing state db")?;
    let pin_released_at: Option<String> = db.conn().query_row(
        "SELECT pin_released_at FROM contribution_settlements WHERE todo_id = ?1",
        [todo_id],
        |r| r.get(0),
    )?;
    assert!(
        pin_released_at.is_some(),
        "pin_released_at must be recorded after confirmed placement"
    );

    // Check reflected todo issue and its uploaded `input` artifact version
    // project safe source reference + digest only (NEVER replaying contributed
    // proposal Markdown onto GitHub!).
    let issues = project.github.issues(REPOSITORY)?;
    let todo_issue = issues
        .iter()
        .find(|iss| iss["title"].as_str() == Some(slug.as_str()))
        .ok_or("expected reflected todo issue for adopted contribution")?;
    let todo_issue_num = todo_issue["number"]
        .as_u64()
        .ok_or("todo issue missing number")?;
    let todo_issue_body = todo_issue["body"].as_str().unwrap_or_default();
    let normalized_issue_body = normalize_ca1(todo_issue_body)
        .replace(&format!("#{todo_issue_num}"), "#<ISSUE>")
        .replace(&format!("issues/{todo_issue_num}"), "issues/<ISSUE>");
    insta::assert_snapshot!(normalized_issue_body, @r"
    <!-- instrukt:todo:<TODO_ID> -->
    **Kind:** change · **Status:** active

    ## Intent

    Adopted outside contribution from acme/contrib-demo#1 (https://github.test/acme/contrib-demo/pull/1).

    - Adopted commit: `<HEAD2>` (comparison base `<BASE>`, target `main`)
    - Offer: `<OFFER2>` (comparison digest `<DIGEST2>`)
    - Contributor: `outsider-dev`
    - Adopted by: `owner-alice` (comment `<DECISION_KEY>`)
    - Local input digest: `<INPUT_DIGEST>`
    ");
    let issue_artifacts = project.github.artifacts(REPOSITORY, todo_issue_num)?;
    let uploaded_input: Vec<String> = issue_artifacts
        .iter()
        .filter(|art| art["artifact"]["name"].as_str() == Some("input"))
        .flat_map(|art| {
            art["versions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["body"].as_str())
                .map(&normalize_ca1)
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(uploaded_input.len(), 1);
    insta::assert_snapshot!(uploaded_input[0], @r"
    Adopted outside contribution from acme/contrib-demo#1 (https://github.test/acme/contrib-demo/pull/1).

    - Adopted commit: `<HEAD2>` (comparison base `<BASE>`, target `main`)
    - Offer: `<OFFER2>` (comparison digest `<DIGEST2>`)
    - Contributor: `outsider-dev`
    - Adopted by: `owner-alice` (comment `<DECISION_KEY>`)
    - Local input digest: `<INPUT_DIGEST>`
    ");

    // Check adoption link comment posted once on source PR naming the
    // reflected todo issue and explaining that later fork pushes are not read,
    // while the source PR stays OPEN.
    let pr_comments_after = project.github.comments(REPOSITORY, pr_number)?;
    let adoption_notices: Vec<&str> = pr_comments_after
        .iter()
        .filter_map(|c| c["body"].as_str())
        .filter(|body| body.starts_with(ADOPTED_MARKER_PREFIX))
        .collect();
    assert_eq!(
        adoption_notices.len(),
        1,
        "expected exactly one adoption link comment: {adoption_notices:?}"
    );
    let normalized_adoption_notice = normalize_ca1(adoption_notices[0])
        .replace(&format!("#{todo_issue_num}"), "#<ISSUE>")
        .replace(&format!("issues/{todo_issue_num}"), "issues/<ISSUE>");
    insta::assert_snapshot!(normalized_adoption_notice, @r"
    <!-- instrukt:contribution:adopted:<TODO_ID>:<OFFER2> -->
    Adopted at `<HEAD2>` by `owner-alice` (offer `<OFFER2>`).

    Work continues on https://github.com/acme/contrib-demo/issues/<ISSUE> (#<ISSUE>).

    This pull request remains open until the adopted change is delivered to `main`. Later pushes to the contributor's fork branch are not read by instrukt; further work continues on the adopted todo's own branch.
    ");

    let pr_json = project
        .github
        .issue(REPOSITORY, pr_number)?
        .ok_or("source PR missing")?;
    assert_eq!(
        pr_json["state"].as_str(),
        Some("open"),
        "adopted outside PR must remain open until delivery"
    );

    // Second tick posts no duplicate adoption notice.
    let t4 = t3_tick + jiff::SignedDuration::from_mins(31);
    project.tick_at(t4);
    let pr_comments_again = project.github.comments(REPOSITORY, pr_number)?;
    let adoption_notices_again = pr_comments_again
        .iter()
        .filter_map(|c| c["body"].as_str())
        .filter(|body| body.starts_with(ADOPTED_MARKER_PREFIX))
        .count();
    assert_eq!(adoption_notices_again, 1);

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
    let (decision, todo_id, disposition_state): (String, Option<String>, String) =
        db.conn().query_row(
            "SELECT decision, todo_id, disposition_state FROM contribution_settlements WHERE pull_request = ?1",
            [pr_number as i64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
    assert_eq!(decision, "decline");
    assert_eq!(todo_id, None);
    assert_eq!(disposition_state, "closed");

    // Verify decline notice posted once and source PR closed.
    let comments_after = project.github.comments(REPOSITORY, pr_number)?;
    let decline_notices: Vec<&str> = comments_after
        .iter()
        .filter_map(|c| c["body"].as_str())
        .filter(|body| body.starts_with(DECLINED_MARKER_PREFIX))
        .collect();
    assert_eq!(
        decline_notices.len(),
        1,
        "expected exactly one decline notice: {decline_notices:?}"
    );
    let pr_after = project
        .github
        .issue(REPOSITORY, pr_number)?
        .ok_or("declined PR missing")?;
    assert_eq!(
        pr_after["state"].as_str(),
        Some("closed"),
        "declined outside PR must be closed"
    );

    // Another tick posts no duplicate decline notice.
    let t3 = t2 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t3);
    let decline_notices_again = project
        .github
        .comments(REPOSITORY, pr_number)?
        .iter()
        .filter_map(|c| c["body"].as_str())
        .filter(|body| body.starts_with(DECLINED_MARKER_PREFIX))
        .count();
    assert_eq!(decline_notices_again, 1);

    Ok(())
}

// spec: project/instrukt/spec/feature/work/contribution-adoption UC-CA3
#[test]
fn delivery_links_the_preserved_contribution() -> TestResult {
    let (mut project, t3) = ContributionProject::opted_in_for_adoption(true, 500)?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-alice", "admin")?;

    let (pr_number, head1) = project.open_outside_pr(
        "contrib-deliver",
        &[("src.txt", "baseline line\ncontrib preserved\n")],
        "feat: preserved outside commit",
        "Deliverable outside change",
        "## Problem\nImproves src.txt.\n\n## Verification\nChecked with cargo test.\n",
        "outsider-ca3",
    )?;
    enqueue_benign_assessment(&project, "adopt");

    let t0: jiff::Timestamp = "2026-12-17T15:00:00Z".parse()?;
    project.tick_at(t0);
    let comments0 = project.github.comments(REPOSITORY, pr_number)?;
    let offer1 = parse_offer_marker(comments0[0]["body"].as_str().ok_or("missing offer1")?)
        .ok_or("missing offer1 marker")?;

    // Owner adopts the current offer.
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "owner-alice",
        "OWNER",
        &format!("adopt {head1} {}", offer1.offer_id),
    )?;
    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t1);

    let todos = list_stored_todos(&project)?;
    assert_eq!(todos.len(), 1);
    let slug = &todos[0].slug;
    let threads = t3.threads();
    assert_eq!(threads.len(), 1);
    let worktree = t3.worktree(&threads[0]);
    assert_eq!(project.env.git(&worktree, ["rev-parse", "HEAD"]), head1);
    assert_eq!(
        project.env.git(&worktree, ["log", "-1", "--format=%an"]),
        "outsider-ca3"
    );

    // 1. Contributor pushes a later fork update while adopted work continues ->
    //    must reach ZERO models and ZERO agents.
    let model_calls_before = project.model.request_count();
    let _later_fork_sha = project.push_replacement_head_as(
        pr_number,
        "contrib-deliver",
        &[("src.txt", "baseline line\nignored later fork push\n")],
        "feat: late fork push after adoption",
        "## Problem\nLate push.\n\n## Verification\nNone.\n",
        "outsider-ca3",
    )?;
    let t2 = t1 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t2);
    assert_eq!(
        project.model.request_count(),
        model_calls_before,
        "post-adoption fork push must reach zero models"
    );
    assert_eq!(
        t3.threads().len(),
        1,
        "post-adoption fork push must start no new agent thread"
    );

    // 2. Make a follow-up local fix commit on `<slug>/work` preserving `head1`.
    std::fs::write(
        worktree.join("src.txt"),
        "baseline line\ncontrib preserved\nlocal fix\n",
    )?;
    project.env.git(&worktree, ["add", "src.txt"]);
    project.env.git(
        &worktree,
        ["commit", "--quiet", "-m", "fix: refine adopted change"],
    );
    let branch_head = project.env.git(&worktree, ["rev-parse", "HEAD"]);
    project.env.git(
        &worktree,
        ["push", "--quiet", "origin", &format!("{slug}/work")],
    );

    // 3. A same-tree rewritten commit on canonical (lacking `head1` in ancestry)
    //    must be REFUSED by `instrukt todo deliver`.
    project
        .repo
        .git(["checkout", "--quiet", "-b", "rewritten-check", "main"]);
    project
        .repo
        .write("src.txt", "baseline line\ncontrib preserved\nlocal fix\n");
    let rewritten_sha = project.repo.commit("squash: drops original commit");
    project.repo.git(["checkout", "--quiet", "main"]);
    project.repo.git(["branch", "-D", "rewritten-check"]);
    let bad_deliver = project
        .env
        .instrukt(project.repo.path())
        .args(["todo", "deliver", "--commit", &rewritten_sha, slug])
        .output()?;
    assert!(
        !bad_deliver.status.success(),
        "deliver must refuse a same-tree commit lacking adopted head in ancestry"
    );
    let bad_deliver_err = String::from_utf8_lossy(&bad_deliver.stderr)
        .replace(&head1, "<HEAD1>")
        .replace(&rewritten_sha, "<REWRITTEN_SHA>")
        .replace(slug, "<SLUG>");
    insta::assert_snapshot!(
        bad_deliver_err,
        @"instrukt: delivered commit `<REWRITTEN_SHA>` does not contain adopted contribution commit `<HEAD1>` in its ancestry"
    );

    // 4. Integrate `<slug>/work` onto `main` preserving original contributor
    //    commit (`--no-ff`), push canonical `main`, and record delivery.
    project.repo.git([
        "merge",
        "--quiet",
        "--no-ff",
        "-m",
        &format!("Merge {slug}/work"),
        &branch_head,
    ]);
    let delivered_sha = project.repo.head();
    project.repo.git(["push", "--quiet", "origin", "main"]);
    project
        .github
        .set_branch(REPOSITORY, "main", &delivered_sha)?;
    let authors_on_main = project.repo.git(["log", "--format=%an", "main"]);
    assert!(
        authors_on_main.lines().any(|a| a == "outsider-ca3"),
        "canonical main must preserve original contributor authorship: {authors_on_main}"
    );
    let deliver_out = project
        .env
        .instrukt(project.repo.path())
        .args(["todo", "deliver", "--commit", &delivered_sha, slug])
        .output()?;
    assert!(
        deliver_out.status.success(),
        "deliver with preserved ancestry must succeed: {}",
        String::from_utf8_lossy(&deliver_out.stderr)
    );

    // 5. Reflection pass publishes the delivery link naming `delivered_sha`
    //    and closes the source PR!
    let t3_tick = t2 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t3_tick);
    let final_comments = project.github.comments(REPOSITORY, pr_number)?;
    let delivery_notices: Vec<&str> = final_comments
        .iter()
        .filter_map(|c| c["body"].as_str())
        .filter(|body| body.starts_with(DELIVERED_MARKER_PREFIX))
        .collect();
    assert_eq!(
        delivery_notices.len(),
        1,
        "expected exactly one delivery link comment: {delivery_notices:?}"
    );
    let todo_id = &todos[0].id;
    let normalized_delivery_notice = delivery_notices[0]
        .replace(todo_id, "<TODO_ID>")
        .replace(&delivered_sha, "<DELIVERED_SHA>")
        .replace(&head1, "<HEAD1>");
    insta::assert_snapshot!(normalized_delivery_notice, @r"
    <!-- instrukt:contribution:delivered:<TODO_ID>:<DELIVERED_SHA> -->
    Delivered to `main` in [`<DELIVERED_SHA>`](https://github.com/acme/contrib-demo/commit/<DELIVERED_SHA>) (preserving adopted commit `<HEAD1>`).

    Tracked in https://github.com/acme/contrib-demo/issues/2 (#2).
    ");
    let final_pr = project
        .github
        .issue(REPOSITORY, pr_number)?
        .ok_or("source PR missing")?;
    assert_eq!(
        final_pr["state"].as_str(),
        Some("closed"),
        "source PR must be closed once adopted change is delivered"
    );
    let home = Home::at_user_home(project.env.home().to_path_buf());
    let db = StateRead::open(&home)?.ok_or("missing state db")?;
    let (disp, recorded_commit): (String, Option<String>) = db.conn().query_row(
        "SELECT disposition_state, delivery_commit FROM contribution_settlements WHERE pull_request = ?1",
        [pr_number as i64],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(disp, "delivered");
    assert_eq!(recorded_commit.as_deref(), Some(delivered_sha.as_str()));

    Ok(())
}

#[test]
fn deliberate_todo_work_rejects_unrelated_branch_and_descendant_before_acceptance_while_resuming_later_fix()
-> TestResult {
    let (mut project, t3) = ContributionProject::opted_in_for_adoption(false, 500)?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-alice", "admin")?;

    let (pr_number, head1) = project.open_outside_pr(
        "contrib-deliberate",
        &[("src.txt", "baseline line\ndeliberate change\n")],
        "feat: deliberate adoption commit",
        "Deliberate placement check",
        "## Problem\nNeeds deliberate placement.\n\n## Verification\nUnit tested.\n",
        "outsider-delib",
    )?;
    enqueue_benign_assessment(&project, "adopt");

    let t0: jiff::Timestamp = "2026-12-17T14:00:00Z".parse()?;
    project.tick_at(t0);
    let comments = project.github.comments(REPOSITORY, pr_number)?;
    let offer = parse_offer_marker(comments[0]["body"].as_str().ok_or("missing offer")?)
        .ok_or("missing offer marker")?;
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "owner-alice",
        "OWNER",
        &format!("adopt {head1} {}", offer.offer_id),
    )?;
    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t1);

    let todos = list_stored_todos(&project)?;
    assert_eq!(todos.len(), 1);
    let slug = &todos[0].slug;
    let todo_id = &todos[0].id;
    let branch = format!("{slug}/work");
    let pin_ref = format!("refs/instrukt/adopted/{todo_id}");

    // 1. Deliberate `todo work` from canonical checkout describes local_commit
    //    placement targeting exact `head1`.
    let describe = project.env.run(project.repo.path(), ["todo", "work", slug]);
    assert!(describe.get_output().status.success());
    let described: serde_json::Value = serde_json::from_slice(&describe.get_output().stdout)?;
    assert_eq!(described["placement"]["admitted"], false);
    assert_eq!(described["placement"]["from"], head1);
    assert_eq!(described["placement"]["base"], head1);
    assert_eq!(described["placement"]["resolution"], "local_commit");
    assert_eq!(described["placement"]["branch"], branch);

    // Prepare a synthetic T3 session we drive deliberately.
    let start = project
        .env
        .command(std::path::Path::new("t3"), project.repo.path())
        .args([
            "thread",
            "start",
            "--title",
            described["placement"]["title"]
                .as_str()
                .ok_or("missing title")?,
            "--",
            project.repo.path().to_str().ok_or("utf8")?,
            "Deliberate session",
        ])
        .output()?;
    assert!(start.status.success());
    let session_id = String::from_utf8(start.stdout)?.trim().to_owned();

    // 2. Unrelated clean branch (from `main`, not `head1`) must be REJECTED
    //    even with matching `--placement-evidence`, leaving custody pin intact.
    let wrong_wt = project.env.path("delib-wrong-main");
    project.repo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        &branch,
        wrong_wt.to_str().ok_or("utf8")?,
        "main",
    ]);
    t3.change(
        &session_id,
        "worktreePath",
        wrong_wt.to_str().ok_or("utf8")?.into(),
    );
    t3.change(&session_id, "branch", branch.clone().into());
    let wrong_proof = runtime_fixture::placement_evidence(
        &project.env,
        &runtime_fixture::NativePlacement {
            cwd: &wrong_wt,
            slug,
            role: "todo-orchestrator",
            session: &session_id,
        },
    );
    let wrong_out = project
        .env
        .instrukt(&wrong_wt)
        .env("T3CODE_THREAD_ID", &session_id)
        .args(["todo", "work", slug, "--placement-evidence", "-"])
        .write_stdin(wrong_proof)
        .output()?;
    assert!(
        !wrong_out.status.success(),
        "unrelated clean branch from main must not establish initial adopted placement"
    );
    assert_eq!(
        project
            .repo
            .git(["rev-parse", "--verify", &format!("{pin_ref}^{{commit}}")])
            .trim(),
        head1,
        "rejected placement must retain custody pin"
    );
    project.repo.git([
        "worktree",
        "remove",
        "--force",
        wrong_wt.to_str().ok_or("utf8")?,
    ]);
    project.repo.git(["branch", "-D", &branch]);

    // 3. Descendant commit on `<slug>/work` BEFORE initial acceptance must also
    //    be REJECTED, leaving custody pin intact.
    let desc_wt = project.env.path("delib-descendant");
    project.repo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        &branch,
        desc_wt.to_str().ok_or("utf8")?,
        &head1,
    ]);
    std::fs::write(desc_wt.join("src.txt"), "baseline line\npremature edit\n")?;
    project.env.git(&desc_wt, ["add", "src.txt"]);
    project
        .env
        .git(&desc_wt, ["commit", "--quiet", "-m", "premature fix"]);
    t3.change(
        &session_id,
        "worktreePath",
        desc_wt.to_str().ok_or("utf8")?.into(),
    );
    let desc_proof = runtime_fixture::placement_evidence(
        &project.env,
        &runtime_fixture::NativePlacement {
            cwd: &desc_wt,
            slug,
            role: "todo-orchestrator",
            session: &session_id,
        },
    );
    let desc_out = project
        .env
        .instrukt(&desc_wt)
        .env("T3CODE_THREAD_ID", &session_id)
        .args(["todo", "work", slug, "--placement-evidence", "-"])
        .write_stdin(desc_proof)
        .output()?;
    assert!(
        !desc_out.status.success(),
        "descendant commit must not establish initial adopted placement"
    );
    assert_eq!(
        project
            .repo
            .git(["rev-parse", "--verify", &format!("{pin_ref}^{{commit}}")])
            .trim(),
        head1,
        "rejected descendant placement must retain custody pin"
    );
    project.repo.git([
        "worktree",
        "remove",
        "--force",
        desc_wt.to_str().ok_or("utf8")?,
    ]);
    project.repo.git(["branch", "-D", &branch]);

    // 4. Exact clean checkout of `head1` establishes initial placement and
    //    releases the custody pin.
    let exact_wt = project.env.path("delib-exact");
    project.repo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        &branch,
        exact_wt.to_str().ok_or("utf8")?,
        &head1,
    ]);
    t3.change(
        &session_id,
        "worktreePath",
        exact_wt.to_str().ok_or("utf8")?.into(),
    );
    let exact_proof = runtime_fixture::placement_evidence(
        &project.env,
        &runtime_fixture::NativePlacement {
            cwd: &exact_wt,
            slug,
            role: "todo-orchestrator",
            session: &session_id,
        },
    );
    let accepted = project
        .env
        .instrukt(&exact_wt)
        .env("T3CODE_THREAD_ID", &session_id)
        .args(["todo", "work", slug, "--placement-evidence", "-"])
        .write_stdin(exact_proof)
        .output()?;
    assert!(
        accepted.status.success(),
        "exact clean adopted commit must establish placement: {}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    assert_eq!(
        project.env.git(&exact_wt, ["log", "-1", "--format=%an"]),
        "outsider-delib"
    );
    let pin_after = project
        .env
        .command(std::path::Path::new("git"), project.repo.path())
        .args(["show-ref", "--verify", "--quiet", &pin_ref])
        .output()?;
    assert!(
        !pin_after.status.success(),
        "custody pin must be released after confirmed deliberate placement"
    );

    // 5. After acceptance, a follow-up fix commit (descendant of `head1`)
    //    survives resumption by the recorded orchestrator.
    std::fs::write(exact_wt.join("src.txt"), "baseline line\nfollow-up fix\n")?;
    project.env.git(&exact_wt, ["add", "src.txt"]);
    project
        .env
        .git(&exact_wt, ["commit", "--quiet", "-m", "fix: follow-up"]);
    let unclaim = project
        .env
        .instrukt(&exact_wt)
        .env("T3CODE_THREAD_ID", &session_id)
        .args(["todo", "update", slug, "--unclaim"])
        .output()?;
    assert!(unclaim.status.success());
    let resumed = project
        .env
        .instrukt(&exact_wt)
        .env("T3CODE_THREAD_ID", &session_id)
        .args(["todo", "work", slug])
        .output()?;
    assert!(
        resumed.status.success(),
        "recorded orchestrator must resume after follow-up fix commit: {}",
        String::from_utf8_lossy(&resumed.stderr)
    );

    Ok(())
}

#[test]
fn hundred_post_offer_comments_and_rejected_commands_never_hide_owner_decision_or_charge_idle_sweeps()
-> TestResult {
    let (mut project, _t3) = ContributionProject::opted_in_for_adoption(true, 500)?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-alice", "admin")?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "outsider-spam", "none")?;

    let (pr_number, head1) = project.open_outside_pr(
        "contrib-long-thread",
        &[("src.txt", "baseline line\nlong discussion fix\n")],
        "feat: long discussion change",
        "Long discussion improvement",
        "## Problem\nFixes an issue.\n\n## Verification\nVerified.\n",
        "outsider-spam",
    )?;
    enqueue_benign_assessment(&project, "adopt");

    let t0: jiff::Timestamp = "2026-12-17T12:00:00Z".parse()?;
    project.tick_at(t0);
    let comments0 = project.github.comments(REPOSITORY, pr_number)?;
    let offer1 = parse_offer_marker(comments0[0]["body"].as_str().ok_or("missing offer1")?)
        .ok_or("missing offer1 marker")?;

    // Seed 99 post-offer comments (so offer + 99 = exactly 100 comments on page 1),
    // including 3 unauthorized `adopt` commands from the outside contributor.
    let bogus_cmd = format!("adopt {head1} {}", offer1.offer_id);
    for idx in 1..=99u32 {
        let body = if matches!(idx, 5 | 50 | 99) {
            bogus_cmd.as_str()
        } else {
            "ordinary discussion reply"
        };
        project.github.seed_comment(
            REPOSITORY,
            pr_number,
            "outsider-spam",
            "FIRST_TIME_CONTRIBUTOR",
            body,
        )?;
    }

    // First sweep processes all 100 comments, rejects the 3 unauthorized commands,
    // and advances the tail cursor without caching page-1's full-page ETag.
    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t1);
    assert!(list_stored_todos(&project)?.is_empty());

    // Unchanged sweep: conditional request must hit 304 and make zero
    // comment-verification, GraphQL, or permission requests.
    let reqs_before_idle = project.github.requests()?.len();
    let t2 = t1 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t2);
    let idle_reqs = &project.github.requests()?[reqs_before_idle..];
    let idle_verifications = idle_reqs
        .iter()
        .filter(|r| {
            r.path.contains("/issues/comments/")
                || (r.path.contains("/graphql") && r.body.contains("userContentEdits"))
                || r.path.contains("/collaborators/outsider-spam/permission")
        })
        .count();
    assert_eq!(
        idle_verifications, 0,
        "unchanged sweep must not re-verify rejected commands: {idle_reqs:?}"
    );
    let idle_comment_gets: Vec<_> = idle_reqs
        .iter()
        .filter(|r| r.method == "GET" && r.path.ends_with(&format!("/issues/{pr_number}/comments")))
        .collect();
    assert_eq!(
        idle_comment_gets.len(),
        1,
        "unchanged sweep must issue one conditional tail read: {idle_comment_gets:?}"
    );
    assert_eq!(
        idle_comment_gets[0].status, 304,
        "unchanged sweep over 100 comments must return 304 Not Modified: {idle_comment_gets:?}"
    );

    // Comment #101 (prose) must NOT re-verify the earlier rejected commands.
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "outsider-spam",
        "FIRST_TIME_CONTRIBUTOR",
        "comment 101 after full page",
    )?;
    let reqs_before_101 = project.github.requests()?.len();
    let t3 = t2 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t3);
    let after_101_reqs = &project.github.requests()?[reqs_before_101..];
    let reverified = after_101_reqs
        .iter()
        .filter(|r| {
            r.path.contains("/issues/comments/")
                || (r.path.contains("/graphql") && r.body.contains("userContentEdits"))
                || r.path.contains("/collaborators/outsider-spam/permission")
        })
        .count();
    assert_eq!(
        reverified, 0,
        "comment #101 must not re-verify previously rejected commands: {after_101_reqs:?}"
    );

    // Comment #102 by an owner (`adopt`) lands past comment #100 and must be
    // read immediately (never hidden behind a stale page-1 ETag).
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "owner-alice",
        "OWNER",
        &format!("adopt {head1} {}", offer1.offer_id),
    )?;
    let t4 = t3 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t4);
    let todos = list_stored_todos(&project)?;
    assert_eq!(
        todos.len(),
        1,
        "owner decision posted as comment #102 must adopt the current offer"
    );
    Ok(())
}

#[test]
fn human_closed_pr_with_pending_decline_and_newer_head_is_never_reopened() -> TestResult {
    let (mut project, _t3) = ContributionProject::opted_in_for_adoption(true, 500)?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-alice", "admin")?;

    let (pr_number, head1) = project.open_outside_pr(
        "contrib-human-close",
        &[("src.txt", "baseline line\ndecline v1\n")],
        "feat: first declined head",
        "Human close test",
        "## Problem\nFixes an issue.\n\n## Verification\nVerified.\n",
        "outsider-dec",
    )?;
    enqueue_benign_assessment(&project, "decline");

    let t0: jiff::Timestamp = "2026-12-17T13:00:00Z".parse()?;
    project.tick_at(t0);
    let comments0 = project.github.comments(REPOSITORY, pr_number)?;
    let offer1 = parse_offer_marker(comments0[0]["body"].as_str().ok_or("missing offer1")?)
        .ok_or("missing offer1 marker")?;

    // Owner declines head1, while the initial close PATCH fails transiently so
    // work NEVER closed the PR and SQLite stays Pending.
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "owner-alice",
        "OWNER",
        &format!("decline {head1} {}", offer1.offer_id),
    )?;
    project.github.respond_once(
        "PATCH",
        &format!("/repos/{REPOSITORY}/pulls/{pr_number}"),
        instrukt_test_support::github::CannedResponse {
            status: 500,
            headers: Vec::new(),
            body: serde_json::json!({"message": "transient close error"}),
        },
    )?;
    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t1);

    // Contributor pushes head2 and a human closes the PR. Work has no
    // decline-close on record (`disposition_state = 'pending'`), so it MUST
    // clear the superseded decline without reopening the human-closed PR.
    let _head2 = project.push_replacement_head(
        pr_number,
        "contrib-human-close",
        &[("src.txt", "baseline line\nreplacement head2\n")],
        "feat: replacement head2",
        "## Problem\nUpdated fix.\n\n## Verification\nVerified v2.\n",
    )?;
    project
        .github
        .edit_issue(REPOSITORY, pr_number, |view| view.closed = true)?;

    let patches_before = project
        .github
        .requests()?
        .into_iter()
        .filter(|r| {
            r.method == "PATCH"
                && r.path
                    .ends_with(&format!("/repos/{REPOSITORY}/pulls/{pr_number}"))
        })
        .count();

    let t2 = t1 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t2);

    let pr_after = project
        .github
        .issue(REPOSITORY, pr_number)?
        .ok_or("PR missing after pass 2")?;
    assert_eq!(
        pr_after["state"].as_str(),
        Some("closed"),
        "a PR closed by someone else must never be reopened by work"
    );
    let patches_after = project
        .github
        .requests()?
        .into_iter()
        .filter(|r| {
            r.method == "PATCH"
                && r.path
                    .ends_with(&format!("/repos/{REPOSITORY}/pulls/{pr_number}"))
        })
        .count();
    assert_eq!(
        patches_after, patches_before,
        "clearing a superseded pending decline on a human-closed PR must not PATCH pull state"
    );
    let home = Home::at_user_home(project.env.home().to_path_buf());
    let remaining: i64 = {
        let db = StateRead::open(&home)?.ok_or("missing state db")?;
        db.conn().query_row(
            "SELECT COUNT(*) FROM contribution_settlements WHERE pull_request = ?1",
            [pr_number as i64],
            |r| r.get(0),
        )?
    };
    assert_eq!(
        remaining, 0,
        "superseded pending decline row must be cleared once head moved"
    );
    Ok(())
}

#[test]
fn work_displaced_decline_close_records_reopen_pending_and_retries_until_confirmed_open()
-> TestResult {
    let (mut project, _t3) = ContributionProject::opted_in_for_adoption(true, 500)?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-alice", "admin")?;

    let (pr_number, head1) = project.open_outside_pr(
        "contrib-displaced-decline",
        &[("src.txt", "baseline line\ndecline v1\n")],
        "feat: first declined head",
        "Displaced decline test",
        "## Problem\nFixes an issue.\n\n## Verification\nVerified.\n",
        "outsider-dec",
    )?;
    enqueue_benign_assessment(&project, "decline");

    let t0: jiff::Timestamp = "2026-12-17T13:00:00Z".parse()?;
    project.tick_at(t0);
    let comments0 = project.github.comments(REPOSITORY, pr_number)?;
    let offer1 = parse_offer_marker(comments0[0]["body"].as_str().ok_or("missing offer1")?)
        .ok_or("missing offer1 marker")?;

    // Owner declines head1. Stage a racing push that overtakes work's own
    // close PATCH: GitHub applies the close and replies with a newer head SHA,
    // then the immediate corrective reopen PATCH fails transiently with 500.
    project.github.seed_comment(
        REPOSITORY,
        pr_number,
        "owner-alice",
        "OWNER",
        &format!("decline {head1} {}", offer1.offer_id),
    )?;
    let displaced_sha = "b".repeat(40);
    project.github.accept_then_respond_once(
        "PATCH",
        &format!("/repos/{REPOSITORY}/pulls/{pr_number}"),
        instrukt_test_support::github::CannedResponse {
            status: 200,
            headers: Vec::new(),
            body: serde_json::json!({
                "number": pr_number,
                "state": "closed",
                "head": { "sha": displaced_sha }
            }),
        },
    )?;
    project.github.respond_once(
        "PATCH",
        &format!("/repos/{REPOSITORY}/pulls/{pr_number}"),
        instrukt_test_support::github::CannedResponse {
            status: 500,
            headers: Vec::new(),
            body: serde_json::json!({"message": "transient immediate reopen error"}),
        },
    )?;
    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t1);

    let home = Home::at_user_home(project.env.home().to_path_buf());
    let state_after_pass1: Option<String> = {
        let db = StateRead::open(&home)?.ok_or("missing state db")?;
        let mut stmt = db.conn().prepare(
            "SELECT disposition_state FROM contribution_settlements WHERE pull_request = ?1",
        )?;
        let mut rows = stmt.query([pr_number as i64])?;
        rows.next()?.map(|r| r.get(0)).transpose()?
    };
    assert_eq!(
        state_after_pass1.as_deref(),
        Some("reopen_pending"),
        "work's own displaced decline close must record reopen_pending before retrying reopen"
    );

    // Align FakeGitHub with the displaced push (`head2`, closed by work above).
    let _head2 = project.push_replacement_head(
        pr_number,
        "contrib-displaced-decline",
        &[("src.txt", "baseline line\nreplacement head2\n")],
        "feat: replacement head2",
        "## Problem\nUpdated fix.\n\n## Verification\nVerified v2.\n",
    )?;
    project
        .github
        .edit_issue(REPOSITORY, pr_number, |view| view.closed = true)?;

    // Pass 2: corrective reopen fails transiently again -> PR remains closed
    // AND the settlement stays reopen_pending in SQLite.
    project.github.respond_once(
        "PATCH",
        &format!("/repos/{REPOSITORY}/pulls/{pr_number}"),
        instrukt_test_support::github::CannedResponse {
            status: 500,
            headers: Vec::new(),
            body: serde_json::json!({"message": "transient reopen retry error"}),
        },
    )?;
    let t2 = t1 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t2);

    let pr_after_pass2 = project
        .github
        .issue(REPOSITORY, pr_number)?
        .ok_or("PR missing after pass 2")?;
    assert_eq!(pr_after_pass2["state"].as_str(), Some("closed"));
    let state_after_pass2: Option<String> = {
        let db = StateRead::open(&home)?.ok_or("missing state db")?;
        let mut stmt = db.conn().prepare(
            "SELECT disposition_state FROM contribution_settlements WHERE pull_request = ?1",
        )?;
        let mut rows = stmt.query([pr_number as i64])?;
        rows.next()?.map(|r| r.get(0)).transpose()?
    };
    assert_eq!(
        state_after_pass2.as_deref(),
        Some("reopen_pending"),
        "failed reopen retry must retain reopen_pending"
    );

    // Pass 3: corrective reopen succeeds -> PR is confirmed open again AND the
    // superseded decline settlement row is deleted so head2 re-enters intake.
    enqueue_benign_assessment(&project, "adopt");
    let t3 = t2 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t3);

    let pr_after_pass3 = project
        .github
        .issue(REPOSITORY, pr_number)?
        .ok_or("PR missing after pass 3")?;
    assert_eq!(
        pr_after_pass3["state"].as_str(),
        Some("open"),
        "displaced replacement head2 must be reopened once work's close is on record"
    );
    let count_after_pass3: i64 = {
        let db = StateRead::open(&home)?.ok_or("missing state db")?;
        db.conn().query_row(
            "SELECT COUNT(*) FROM contribution_settlements WHERE pull_request = ?1",
            [pr_number as i64],
            |r| r.get(0),
        )?
    };
    assert_eq!(
        count_after_pass3, 0,
        "superseded decline row must be deleted once the PR is confirmed open"
    );
    Ok(())
}
