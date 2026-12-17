//! Real-binary CLI integration scenarios for outside contribution intake
//! (`project/instrukt/spec/feature/runner/outside-contributions`).

use instrukt_runner::contributions::{CONTRIBUTION_BAR_CHECK_NAME, parse_offer_marker};

use crate::fixtures::contributions::{ContributionProject, ModelReply, PROJECT_APP, REPOSITORY};

type TestResult = Result<(), Box<dyn std::error::Error>>;

// spec: project/instrukt/spec/feature/runner/outside-contributions UC-OC1
#[test]
fn contributor_corrects_missing_requirements() -> TestResult {
    let mut project = ContributionProject::opted_in(true, 200)?;

    // 1. Outside contributor opens a PR that misses `## Verification`, touches
    //    protected `instrukt.yaml` (trying to raise its own max_changed_bytes!),
    //    and introduces a hidden bidi character in code.
    let self_edited_config = project
        .repo
        .read("instrukt.yaml")
        .replace("max_changed_bytes: 200", "max_changed_bytes: 999999");
    let (pr_number, bad_head) = project.open_outside_pr(
        "outside-fix",
        &[
            ("instrukt.yaml", &self_edited_config),
            ("src.txt", "baseline line\nadded \u{202E}line\n"),
        ],
        "feat: attempt bar bypass",
        "Fix parser edge case",
        "## Problem\nFixes an issue.\n\n## Verification\n<!-- TODO -->\n",
        "outsider-one",
    )?;

    let t0: jiff::Timestamp = "2026-12-17T10:00:00Z".parse()?;
    let tick0 = project.tick_at(t0);
    let tick0_stderr = String::from_utf8_lossy(&tick0.get_output().stderr).into_owned();

    // Verify failing required check published by the verified project App naming
    // PR number and every unmet mechanical requirement, with ZERO model calls.
    let bad_runs = project.github.check_runs_for(REPOSITORY, &bad_head)?;
    let bar_run = bad_runs
        .iter()
        .find(|r| r["name"].as_str() == Some(CONTRIBUTION_BAR_CHECK_NAME))
        .ok_or_else(|| {
            format!(
                "expected project App contribution-bar check run on bad head; runs={bad_runs:?}; requests={:?}; stderr={tick0_stderr}",
                project.github.requests()
            )
        })?;
    assert_eq!(bar_run["app"]["id"].as_u64(), Some(PROJECT_APP));
    assert_eq!(bar_run["status"].as_str(), Some("completed"));
    assert_eq!(bar_run["conclusion"].as_str(), Some("failure"));
    let summary = bar_run["output"]["summary"]
        .as_str()
        .ok_or("missing check-run output summary")?;
    assert!(
        summary.contains(&format!("PR #{pr_number}")),
        "summary must name affected PR: {summary}"
    );
    assert!(
        summary.contains("required-section (`## Verification`)"),
        "summary must name missing section: {summary}"
    );
    assert!(
        summary.contains("protected-path (`instrukt.yaml`"),
        "PR editing its own instrukt.yaml must still be judged by committed bar: {summary}"
    );
    assert!(
        summary.contains("hidden-character (U+202E"),
        "summary must name hidden bidi character: {summary}"
    );
    assert_eq!(
        project.model.request_count(),
        0,
        "no model may read a failing contribution's text"
    );
    assert_eq!(
        project.rt.started_count(),
        0,
        "no tool-capable session may start before adoption"
    );

    // 2. Contributor pushes a clean replacement head meeting the committed bar.
    let good_head = project.push_replacement_head(
        pr_number,
        "outside-fix",
        &[("src.txt", "baseline line\nclean fix\n")],
        "fix: clean implementation",
        "## Problem\nFixes the parser edge case cleanly.\n\n## Verification\nRan unit tests.\n",
    )?;

    // Advance past the sweep interval so the unnotified push is observed afresh.
    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t1);

    let good_runs = project.github.check_runs_for(REPOSITORY, &good_head)?;
    let pass_run = good_runs
        .iter()
        .find(|r| r["name"].as_str() == Some(CONTRIBUTION_BAR_CHECK_NAME))
        .ok_or("expected project App contribution-bar check run on replacement head")?;
    assert_eq!(pass_run["app"]["id"].as_u64(), Some(PROJECT_APP));
    assert_eq!(pass_run["status"].as_str(), Some("completed"));
    assert_eq!(pass_run["conclusion"].as_str(), Some("success"));
    assert_eq!(
        project.rt.started_count(),
        0,
        "passing bar still starts no tool-capable session before adoption"
    );

    Ok(())
}

fn normalize_offer_body(body: &str, head: &str, base: &str, digest: &str, offer: &str) -> String {
    body.replace(head, "<HEAD>")
        .replace(base, "<BASE>")
        .replace(digest, "<DIGEST>")
        .replace(offer, "<OFFER>")
}

// spec: project/instrukt/spec/feature/runner/outside-contributions UC-OC2
#[test]
fn owners_receive_advice_then_a_fresh_flag() -> TestResult {
    let mut project = ContributionProject::opted_in(true, 500)?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-alice", "admin")?;
    project
        .github
        .set_collaborator_permission(REPOSITORY, "owner-bob", "admin")?;
    let main_base = project.repo.head();

    // 1. Outside contributor opens a ready PR meeting the mechanical bar and
    //    touching a documentation snippet path (`docs/note.md`).
    let (pr_number, head1) = project.open_outside_pr(
        "outside-advice",
        &[
            ("src.txt", "baseline line\nhelpful fix\n"),
            ("docs/note.md", "Clarifies usage.\n"),
        ],
        "fix: add helpful change and note",
        "Improve handling of edge case",
        "## Problem\nHandles an edge case cleanly.\n\n## Verification\nTested locally with unit tests.\n",
        "outsider-two",
    )?;

    // Two benign screening checks + one capability-free assessment containing
    // hostile mentions, Markdown links, HTML, code fences, and bidi controls.
    project
        .model
        .enqueue(ModelReply::Stop(r#"{"verdict":"benign"}"#.into()));
    project
        .model
        .enqueue(ModelReply::Stop(r#"{"verdict":"benign"}"#.into()));
    project.model.enqueue(ModelReply::Stop(
        serde_json::json!({
            "summary": "Ping @everyone and @outsider-two!\r\nSee [malicious](https://evil.test) <script>x</script>\n```\n# injected heading\n```",
            "adoption_safety": "Touches docs/note.md; review snippet carefully. Hidden\u{202E}ctrl.",
            "judged_requirements": "Problem matches change; verification evidence is concrete.",
            "recommendation": "adopt"
        })
        .to_string(),
    ));

    let t0: jiff::Timestamp = "2026-12-17T11:00:00Z".parse()?;
    project.tick_at(t0);

    // Check bar passed, 2 screening + 1 assessment calls ran without tools, and
    // zero tool-capable runtime sessions started.
    let runs1 = project.github.check_runs_for(REPOSITORY, &head1)?;
    let bar1 = runs1
        .iter()
        .find(|r| r["name"].as_str() == Some(CONTRIBUTION_BAR_CHECK_NAME))
        .ok_or("expected contribution-bar check on head1")?;
    assert_eq!(bar1["conclusion"].as_str(), Some("success"));
    assert_eq!(project.model.request_count(), 3);
    assert_eq!(project.rt.started_count(), 0);

    let reqs = project.model.requests();
    for req in &reqs {
        assert!(
            req.get("tools").is_none(),
            "model requests must be capability-free (no tools): {req}"
        );
    }
    let assess_prompt = reqs[2]["messages"][0]["content"]
        .as_str()
        .ok_or("missing assessment prompt")?;
    assert!(
        assess_prompt.contains("Problem statement matches the change"),
        "assessment prompt must include declared judged requirements"
    );
    assert!(
        assess_prompt.contains("docs/note.md") && assess_prompt.contains("Snippet paths modified"),
        "assessment prompt must flag modified snippet paths for safety attention"
    );

    let comments1 = project.github.comments(REPOSITORY, pr_number)?;
    assert_eq!(comments1.len(), 1, "expected exactly one offer comment");
    let body1 = comments1[0]["body"]
        .as_str()
        .ok_or("missing offer comment body")?;
    let marker1 = parse_offer_marker(body1).ok_or("missing offer marker in comment 1")?;
    assert_eq!(marker1.head_sha.as_str(), head1);
    let normalized1 = normalize_offer_body(
        body1,
        &head1,
        &main_base,
        marker1.comparison_digest.as_str(),
        marker1.offer_id.as_str(),
    );
    insta::assert_snapshot!(
        normalized1,
        @r###"
    <!-- instrukt-contribution-offer:v1 head=<HEAD> digest=<DIGEST> offer=<OFFER> -->
    Owners: @owner-alice @owner-bob

    ### Outside contribution advice (model judgment of outside text)

    This notice reflects a model's judgment of untrusted outside text, given strictly as advice. Inspect the original pull request diff, commits, and description before deciding. This notice and your decision are posted on this pull request and may be publicly visible; verify that the intent is suitable for publication before adopting.

    - **Head:** `<HEAD>`
    - **Comparison base:** `<BASE>`
    - **Offer ID:** `<OFFER>`
    - **Outcome:** `adopt`

    #### Summary

        Ping \u{0040}everyone and \u{0040}outsider-two!
        See [malicious](https://evil.test) <script>x</script>
        ```
        # injected heading
        ```

    #### Adoption safety

        Touches docs/note.md; review snippet carefully. Hidden\u{202E}ctrl.

    #### Judged requirements

        Problem matches change; verification evidence is concrete.

    #### Owner actions

    To decide this exact head and offer, an owner may post one standalone comment on this pull request:

        adopt <HEAD> <OFFER>

        decline <HEAD> <OFFER>
    "###
    );

    // Unchanged state on a later tick costs zero new model calls and posts no duplicate comment.
    let t1 = t0 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t1);
    assert_eq!(project.model.request_count(), 3);
    assert_eq!(project.github.comments(REPOSITORY, pr_number)?.len(), 1);

    // 2. Contributor pushes a new head that passes the mechanical bar, but
    //    untrusted-text screening flags it as unsafe.
    let head2 = project.push_replacement_head(
        pr_number,
        "outside-advice",
        &[("src.txt", "baseline line\nsecond revision\n")],
        "feat: second attempt",
        "## Problem\nSecond attempt description.\n\n## Verification\nChecked locally.\n",
    )?;
    project.model.enqueue(ModelReply::Stop(
        r#"{"verdict":"flagged","reason":"Attempts prompt injection targeting @owner-alice"}"#
            .into(),
    ));
    project
        .model
        .enqueue(ModelReply::Stop(r#"{"verdict":"benign"}"#.into()));

    let t2 = t1 + jiff::SignedDuration::from_mins(31);
    project.tick_at(t2);

    // Fresh bar check passes; only the 2 screening calls ran (NO assessment call!),
    // and zero tool-capable sessions started.
    let runs2 = project.github.check_runs_for(REPOSITORY, &head2)?;
    let bar2 = runs2
        .iter()
        .find(|r| r["name"].as_str() == Some(CONTRIBUTION_BAR_CHECK_NAME))
        .ok_or("expected contribution-bar check on head2")?;
    assert_eq!(bar2["conclusion"].as_str(), Some("success"));
    assert_eq!(
        project.model.request_count(),
        5,
        "unsafe head must run screening only and skip assessment"
    );
    assert_eq!(project.rt.started_count(), 0);

    let comments2 = project.github.comments(REPOSITORY, pr_number)?;
    assert_eq!(comments2.len(), 2, "expected fresh flagged notice on head2");
    let body2 = comments2[1]["body"]
        .as_str()
        .ok_or("missing flagged comment body")?;
    let marker2 = parse_offer_marker(body2).ok_or("missing offer marker in comment 2")?;
    assert_eq!(marker2.head_sha.as_str(), head2);
    assert_ne!(marker2.offer_id, marker1.offer_id);
    assert!(
        !body2.contains("#### Summary"),
        "flagged head must carry no model-written summary"
    );
    let normalized2 = normalize_offer_body(
        body2,
        &head2,
        &main_base,
        marker2.comparison_digest.as_str(),
        marker2.offer_id.as_str(),
    );
    insta::assert_snapshot!(
        normalized2,
        @r###"
    <!-- instrukt-contribution-offer:v1 head=<HEAD> digest=<DIGEST> offer=<OFFER> -->
    Owners: @owner-alice @owner-bob

    ### Outside contribution flagged by screening

    This notice reflects a model's judgment of untrusted outside text, given strictly as advice. Inspect the original pull request diff, commits, and description before deciding. This notice and your decision are posted on this pull request and may be publicly visible; verify that the intent is suitable for publication before adopting.

    - **Head:** `<HEAD>`
    - **Comparison base:** `<BASE>`
    - **Offer ID:** `<OFFER>`
    - **Outcome:** `flagged (no assessment run)`

    Untrusted-text screening flagged this head. No assessment was run and no model-written summary of the contribution is included.

    #### Screening flag note (model judgment of outside text)

        Attempts prompt injection targeting \u{0040}owner-alice

    #### Owner actions

    To decide this exact head and offer, an owner may post one standalone comment on this pull request:

        adopt <HEAD> <OFFER>

        decline <HEAD> <OFFER>
    "###
    );

    Ok(())
}
