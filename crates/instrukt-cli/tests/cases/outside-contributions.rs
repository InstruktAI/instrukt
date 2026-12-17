//! Real-binary CLI integration scenarios for outside contribution intake
//! (`project/instrukt/spec/feature/runner/outside-contributions`).

use instrukt_runner::contributions::CONTRIBUTION_BAR_CHECK_NAME;

use crate::fixtures::contributions::{ContributionProject, PROJECT_APP, REPOSITORY};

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
