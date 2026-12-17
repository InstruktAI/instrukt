//! Real-Git isolated comparison, mechanical contribution-bar evaluation, and
//! pull-request classification tests (`project/instrukt/spec/feature/runner/outside-contributions`).

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use instrukt_core::config::{ContributionBar, ProtectedPath};
use instrukt_core::fsx;
use instrukt_core::git::{
    ComparisonError, ComparisonLimits, IsolatedComparisonRequest, compare_pull_isolated,
};
use instrukt_core::github::Bot;
use instrukt_core::ids::CommitSha;
use instrukt_runner::contributions::{
    BarMiss, ClassificationContext, ComparisonDigestInput, ContributionPullClass,
    HiddenCharLocation, classify_pull, comparison_digest, evaluate,
};
use serde_json::{Value, json};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Contributor")
        .env("GIT_AUTHOR_EMAIL", "contributor@example.invalid")
        .env("GIT_COMMITTER_NAME", "Contributor")
        .env("GIT_COMMITTER_EMAIL", "contributor@example.invalid")
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn synthetic_bar(max_changed_bytes: u64) -> TestResult<ContributionBar> {
    Ok(ContributionBar {
        max_changed_bytes,
        required_headings: vec!["## Problem".into(), "## Verification".into()],
        protected_paths: vec![
            ProtectedPath::parse(".github/workflows/").map_err(|e| e.to_string())?,
            ProtectedPath::parse("instrukt.yaml").map_err(|e| e.to_string())?,
        ],
        judged_requirements: vec!["Explain the problem clearly".into()],
        dependency_bots: vec![Bot {
            login: "dependabot[bot]".into(),
            id: 49_699_333,
            node_id: "MDM6Qm90NDk2OTkzMzM=".into(),
        }],
    })
}

fn valid_body() -> &'static str {
    "## Problem\nFixes an edge case.\n\n## Verification\nRan unit tests.\n"
}

struct GitFixture {
    _root: tempfile::TempDir,
    bare_path: std::path::PathBuf,
    work_path: std::path::PathBuf,
    base_sha: CommitSha,
}

impl GitFixture {
    fn new() -> TestResult<Self> {
        let root = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-cmp-test-"))?;
        let bare_path = root.path().join("origin.git");
        let work_path = root.path().join("work");
        fsx::create_dir_all(&bare_path)?;
        fsx::create_dir_all(&work_path)?;
        git(&bare_path, &["init", "--bare", "--quiet"])?;
        git(&work_path, &["init", "--quiet", "--initial-branch=main"])?;
        git(
            &work_path,
            &["remote", "add", "origin", bare_path.to_str().ok_or("utf8")?],
        )?;
        fsx::write(work_path.join("hello.txt"), b"line one\nline two\n")?;
        fsx::write(work_path.join("run.sh"), b"#!/bin/sh\necho hi\n")?;
        fsx::write(work_path.join("blob.bin"), b"\x00\x01\x02\x03")?;
        fsx::create_dir_all(work_path.join(".github/workflows"))?;
        fsx::write(work_path.join(".github/workflows/ci.yml"), b"name: ci\n")?;
        git(&work_path, &["add", "."])?;
        git(&work_path, &["commit", "--quiet", "-m", "initial commit"])?;
        git(&work_path, &["push", "--quiet", "origin", "main"])?;
        let base_sha = CommitSha::parse(&git(&work_path, &["rev-parse", "HEAD"])?)?;
        Ok(Self {
            _root: root,
            bare_path,
            work_path,
            base_sha,
        })
    }

    fn reset_to_main(&self) -> TestResult {
        git(
            &self.work_path,
            &["checkout", "--quiet", "--force", "-B", "pr-branch", "main"],
        )?;
        Ok(())
    }

    fn publish_pr(&self, number: u64) -> TestResult<CommitSha> {
        let sha = CommitSha::parse(&git(&self.work_path, &["rev-parse", "HEAD"])?)?;
        let refspec = format!("HEAD:refs/pull/{number}/head");
        git(
            &self.work_path,
            &["push", "--quiet", "--force", "origin", &refspec],
        )?;
        Ok(sha)
    }

    fn bare_url(&self) -> TestResult<&str> {
        self.bare_path
            .to_str()
            .ok_or_else(|| "bare path is not UTF-8".into())
    }
}

#[test]
fn real_git_comparison_accounts_for_moves_binaries_modes_gitlinks_attributes_and_snippets()
-> TestResult {
    let fx = GitFixture::new()?;
    let bar = synthetic_bar(500)?;

    // 1. Move (rename) counts both removed and added bytes and checks protected path on old side.
    fx.reset_to_main()?;
    git(
        &fx.work_path,
        &["mv", ".github/workflows/ci.yml", "moved-ci.yml"],
    )?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "move workflow"])?;
    let move_sha = fx.publish_pr(1)?;
    let cmp = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 1,
        expected_head: &move_sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits::default(),
    })?;
    assert_eq!(cmp.merge_base, fx.base_sha);
    let eval = evaluate(&cmp, "Move workflow", valid_body(), &bar);
    // "name: ci\n" is 9 bytes; moved counts both deletion (9) + addition (9) = 18.
    assert_eq!(eval.changed_bytes, 18);
    assert!(eval.misses.iter().any(|m| matches!(
        m,
        BarMiss::ProtectedPath { path, .. } if path == ".github/workflows/ci.yml"
    )));

    // 2. Mode-only change counts 0 bytes and records mode_changes inventory.
    fx.reset_to_main()?;
    git(&fx.work_path, &["update-index", "--chmod=+x", "run.sh"])?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "chmod script"])?;
    let mode_sha = fx.publish_pr(2)?;
    let cmp = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 2,
        expected_head: &mode_sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits::default(),
    })?;
    let eval = evaluate(&cmp, "Make executable", valid_body(), &bar);
    assert_eq!(eval.changed_bytes, 0);
    assert!(eval.passed());
    assert_eq!(eval.inventory.mode_changes.len(), 1);
    assert_eq!(eval.inventory.mode_changes[0].old_mode, "100644");
    assert_eq!(eval.inventory.mode_changes[0].new_mode, "100755");

    // 3. Binary replacement counts both full objects (4 + 6 = 10) and records nontext inventory.
    fx.reset_to_main()?;
    fsx::write(fx.work_path.join("blob.bin"), b"\x00\x09\x08\x07\x06\x05")?;
    git(&fx.work_path, &["add", "blob.bin"])?;
    git(
        &fx.work_path,
        &["commit", "--quiet", "-m", "replace binary"],
    )?;
    let bin_sha = fx.publish_pr(3)?;
    let cmp = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 3,
        expected_head: &bin_sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits::default(),
    })?;
    let eval = evaluate(&cmp, "Replace binary", valid_body(), &bar);
    assert_eq!(eval.changed_bytes, 10);
    assert!(eval.passed());
    assert_eq!(eval.inventory.nontext_changes.len(), 1);
    assert_eq!(eval.inventory.nontext_changes[0].old_bytes, 4);
    assert_eq!(eval.inventory.nontext_changes[0].new_bytes, 6);

    // 4. Gitlink addition counts 40-byte raw OID without traversing submodule.
    fx.reset_to_main()?;
    let target_oid = fx.base_sha.as_str();
    let cacheinfo = format!("160000,{target_oid},submod");
    git(
        &fx.work_path,
        &["update-index", "--add", "--cacheinfo", &cacheinfo],
    )?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "add gitlink"])?;
    let gitlink_sha = fx.publish_pr(4)?;
    let cmp = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 4,
        expected_head: &gitlink_sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits::default(),
    })?;
    let eval = evaluate(&cmp, "Add gitlink", valid_body(), &bar);
    assert_eq!(eval.changed_bytes, 40);
    assert!(eval.passed());
    assert_eq!(eval.inventory.gitlink_changes.len(), 1);

    // 5. `.gitattributes` and snippet edits: attributes cannot alter raw CRLF bytes;
    //    snippet edit is inventoried without blanket rejection.
    fx.reset_to_main()?;
    fsx::write(
        fx.work_path.join(".gitattributes"),
        b"*.txt filter=custom text eol=lf\n",
    )?;
    fsx::create_dir_all(fx.work_path.join("docs/project"))?;
    fsx::write(fx.work_path.join("docs/project/guide.md"), b"Guide\r\n")?;
    git(
        &fx.work_path,
        &["add", ".gitattributes", "docs/project/guide.md"],
    )?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "update docs"])?;
    let attr_sha = fx.publish_pr(5)?;
    let cmp = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 5,
        expected_head: &attr_sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits::default(),
    })?;
    let eval = evaluate(&cmp, "Update docs", valid_body(), &bar);
    // ".gitattributes" = 32 bytes, "Guide\r\n" = 7 bytes -> 39 raw bytes.
    assert_eq!(eval.changed_bytes, 39);
    assert!(eval.passed());
    assert_eq!(
        eval.inventory.snippet_paths,
        vec!["docs/project/guide.md".to_owned()]
    );

    Ok(())
}

#[test]
fn real_git_comparison_rejects_hidden_unicode_ambiguous_base_moved_head_and_limits() -> TestResult {
    let fx = GitFixture::new()?;
    let bar = synthetic_bar(500)?;

    // 1. Hidden bidi character in introduced text and commit message.
    fx.reset_to_main()?;
    fsx::write(
        fx.work_path.join("hello.txt"),
        "line one\nline \u{202E}two\n".as_bytes(),
    )?;
    git(&fx.work_path, &["add", "hello.txt"])?;
    git(
        &fx.work_path,
        &["commit", "--quiet", "-m", "fix\u{200B} message"],
    )?;
    let hidden_sha = fx.publish_pr(10)?;
    let cmp = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 10,
        expected_head: &hidden_sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits::default(),
    })?;
    let eval = evaluate(
        &cmp,
        "Title\u{2066}",
        "## Problem\nDesc\u{200D}\n\n## Verification\nOk\n",
        &bar,
    );
    assert!(!eval.passed());
    assert!(eval.misses.iter().any(|m| matches!(
        m,
        BarMiss::HiddenCharacter {
            location: HiddenCharLocation::Title,
            codepoint: 0x2066
        }
    )));
    assert!(eval.misses.iter().any(|m| matches!(
        m,
        BarMiss::HiddenCharacter {
            location: HiddenCharLocation::Description,
            codepoint: 0x200D
        }
    )));
    assert!(eval.misses.iter().any(|m| matches!(
        m,
        BarMiss::HiddenCharacter {
            location: HiddenCharLocation::CommitMessage { index: 0 },
            codepoint: 0x200B
        }
    )));
    assert!(eval.misses.iter().any(|m| matches!(
        m,
        BarMiss::HiddenCharacter {
            location: HiddenCharLocation::IntroducedText { path },
            codepoint: 0x202E
        } if path == "hello.txt"
    )));

    // 2. Moved head fails closed with HeadMoved.
    let err = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 10,
        expected_head: &fx.base_sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits::default(),
    });
    assert!(matches!(err, Err(ComparisonError::HeadMoved { .. })));

    // 3. Resource limit (max_files = 1) fails closed on 2-file change.
    fx.reset_to_main()?;
    fsx::write(fx.work_path.join("a.txt"), b"a\n")?;
    fsx::write(fx.work_path.join("b.txt"), b"b\n")?;
    git(&fx.work_path, &["add", "a.txt", "b.txt"])?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "two files"])?;
    let two_files_sha = fx.publish_pr(11)?;
    let err = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 11,
        expected_head: &two_files_sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits {
            max_files: 1,
            ..ComparisonLimits::default()
        },
    });
    assert!(matches!(err, Err(ComparisonError::ResourceLimit(_))));

    // 4. Criss-cross merge produces two merge bases -> AmbiguousMergeBase.
    git(
        &fx.work_path,
        &["checkout", "--quiet", "-B", "branch-a", "main"],
    )?;
    fsx::write(fx.work_path.join("a-only.txt"), b"a1\n")?;
    git(&fx.work_path, &["add", "a-only.txt"])?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "a1"])?;
    git(
        &fx.work_path,
        &["checkout", "--quiet", "-B", "branch-b", "main"],
    )?;
    fsx::write(fx.work_path.join("b-only.txt"), b"b1\n")?;
    git(&fx.work_path, &["add", "b-only.txt"])?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "b1"])?;

    git(&fx.work_path, &["checkout", "--quiet", "branch-a"])?;
    git(
        &fx.work_path,
        &["merge", "--quiet", "--no-edit", "branch-b"],
    )?;
    let merge_a = git(&fx.work_path, &["rev-parse", "HEAD"])?;
    git(&fx.work_path, &["checkout", "--quiet", "branch-b"])?;
    git(
        &fx.work_path,
        &["merge", "--quiet", "--no-edit", "branch-a^1"],
    )?;
    let criss_sha = fx.publish_pr(12)?;
    // Advance origin/main to merge_a so `main` and `refs/pull/12/head` have 2 merge bases.
    git(
        &fx.work_path,
        &[
            "push",
            "--quiet",
            "--force",
            "origin",
            &format!("{merge_a}:refs/heads/main"),
        ],
    )?;
    let err = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 12,
        expected_head: &criss_sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits::default(),
    });
    assert!(matches!(
        err,
        Err(ComparisonError::AmbiguousMergeBase { count: 2 })
    ));

    Ok(())
}

#[test]
fn pure_bar_checks_empty_and_comment_sections_exact_byte_boundaries_and_digest() -> TestResult {
    let fx = GitFixture::new()?;
    fx.reset_to_main()?;
    // Original hello.txt: "line one\nline two\n". Replace "line two\n" (9) with "line 2\r\n" (8) => 17 bytes.
    fsx::write(fx.work_path.join("hello.txt"), b"line one\nline 2\r\n")?;
    git(&fx.work_path, &["add", "hello.txt"])?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "edit one line"])?;
    let sha = fx.publish_pr(20)?;
    let cmp = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 20,
        expected_head: &sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits::default(),
    })?;

    // Exact byte boundary: 17 == 17 passes, 17 > 16 fails.
    let bar_exact = synthetic_bar(17)?;
    let eval_pass = evaluate(&cmp, "Exact", valid_body(), &bar_exact);
    assert_eq!(eval_pass.changed_bytes, 17);
    assert!(eval_pass.passed());

    let bar_over = synthetic_bar(16)?;
    let eval_over = evaluate(&cmp, "Over", valid_body(), &bar_over);
    assert_eq!(eval_over.changed_bytes, 17);
    assert!(matches!(
        eval_over.misses.as_slice(),
        [BarMiss::SizeExceeded {
            changed_bytes: 17,
            max_changed_bytes: 16
        }]
    ));

    // HTML-comment-only and empty-codeblock sections fail MissingSection.
    let comment_only =
        "## Problem\n<!-- describe the problem -->\n\n## Verification\n```\n   \n```\n";
    let eval_missing = evaluate(&cmp, "Comments", comment_only, &bar_exact);
    assert_eq!(eval_missing.misses.len(), 2);
    assert!(eval_missing.misses.contains(&BarMiss::MissingSection {
        heading: "## Problem".into()
    }));
    assert!(eval_missing.misses.contains(&BarMiss::MissingSection {
        heading: "## Verification".into()
    }));

    // Nested subsection with real text satisfies parent required heading.
    let nested = "## Problem\n### Root cause\nReal detail.\n\n## Verification\nPassed.\n";
    let eval_nested = evaluate(&cmp, "Nested", nested, &bar_exact);
    assert!(eval_nested.passed());

    // Comparison digest changes when any input (including bar or body) changes.
    let d1 = comparison_digest(&ComparisonDigestInput {
        repository: "acme/widget",
        pull_number: 20,
        head: &cmp.head,
        target_branch: "main",
        merge_base: &cmp.merge_base,
        title: "Exact",
        body: valid_body(),
        bar: &bar_exact,
    });
    let d2 = comparison_digest(&ComparisonDigestInput {
        repository: "acme/widget",
        pull_number: 20,
        head: &cmp.head,
        target_branch: "main",
        merge_base: &cmp.merge_base,
        title: "Exact",
        body: valid_body(),
        bar: &bar_over,
    });
    let d3 = comparison_digest(&ComparisonDigestInput {
        repository: "acme/widget",
        pull_number: 20,
        head: &cmp.head,
        target_branch: "main",
        merge_base: &cmp.merge_base,
        title: "Edited",
        body: valid_body(),
        bar: &bar_exact,
    });
    assert_ne!(d1, d2);
    assert_ne!(d1, d3);

    Ok(())
}

struct SampleActor<'a> {
    user_type: &'a str,
    login: &'a str,
    id: u64,
    node_id: &'a str,
    assoc: Option<&'a str>,
}

fn sample_pr(number: u64, draft: bool, actor: SampleActor<'_>, head_repo: Value) -> Value {
    json!({
        "number": number,
        "draft": draft,
        "title": "Sample PR",
        "body": valid_body(),
        "html_url": format!("https://github.com/acme/widget/pull/{number}"),
        "author_association": actor.assoc,
        "user": {
            "type": actor.user_type,
            "login": actor.login,
            "id": actor.id,
            "node_id": actor.node_id,
        },
        "head": {
            "sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "ref": "feature",
            "repo": head_repo,
        },
        "base": {
            "ref": "main",
            "sha": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        }
    })
}

#[test]
fn classify_pull_separates_all_eight_buckets_before_fork_routing() -> TestResult {
    let bar = synthetic_bar(100)?;
    let own_bot = Bot {
        login: "acme-reviewer[bot]".into(),
        id: 1001,
        node_id: "BOT_OWN".into(),
    };
    let trusted_bot = Bot {
        login: "acme-helper[bot]".into(),
        id: 1002,
        node_id: "BOT_TRUSTED".into(),
    };
    let todo_pulls = BTreeSet::from([3u64]);
    let settled_pulls = BTreeSet::from([2u64]);
    let own_bots = vec![own_bot];
    let trusted_bots = vec![trusted_bot];
    let ctx = ClassificationContext {
        todo_pulls: &todo_pulls,
        settled_pulls: &settled_pulls,
        own_app_bots: &own_bots,
        trusted_bots: &trusted_bots,
    };
    let same_repo = json!({ "full_name": "acme/widget" });
    let fork_repo = json!({ "full_name": "outsider/widget" });
    let ext = || SampleActor {
        user_type: "User",
        login: "ext",
        id: 10,
        node_id: "U10",
        assoc: Some("NONE"),
    };

    // 1. Draft
    assert_eq!(
        classify_pull(
            &sample_pr(1, true, ext(), fork_repo.clone()),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::Draft
    );

    // 2. Settled (remains excluded even on fork pushes)
    assert_eq!(
        classify_pull(
            &sample_pr(2, false, ext(), fork_repo.clone()),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::Settled { number: 2 }
    );

    // 3. Todo-owned
    assert_eq!(
        classify_pull(
            &sample_pr(3, false, ext(), same_repo.clone()),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::TodoOwned { number: 3 }
    );

    // 4. Verified dependency bot
    assert_eq!(
        classify_pull(
            &sample_pr(
                4,
                false,
                SampleActor {
                    user_type: "Bot",
                    login: "dependabot[bot]",
                    id: 49_699_333,
                    node_id: "MDM6Qm90NDk2OTkzMzM=",
                    assoc: Some("NONE"),
                },
                same_repo.clone(),
            ),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::DependencyBot { number: 4 }
    );

    // 5. Own App bot (including reviewer App)
    assert_eq!(
        classify_pull(
            &sample_pr(
                5,
                false,
                SampleActor {
                    user_type: "Bot",
                    login: "acme-reviewer[bot]",
                    id: 1001,
                    node_id: "BOT_OWN",
                    assoc: Some("NONE"),
                },
                same_repo.clone(),
            ),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::OwnAppBot { number: 5 }
    );

    // 6. Trusted same-repository human & bot
    assert_eq!(
        classify_pull(
            &sample_pr(
                6,
                false,
                SampleActor {
                    user_type: "User",
                    login: "alice",
                    id: 20,
                    node_id: "U20",
                    assoc: Some("COLLABORATOR"),
                },
                same_repo.clone(),
            ),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::TrustedSameRepo { number: 6 }
    );
    assert_eq!(
        classify_pull(
            &sample_pr(
                7,
                false,
                SampleActor {
                    user_type: "Bot",
                    login: "acme-helper[bot]",
                    id: 1002,
                    node_id: "BOT_TRUSTED",
                    assoc: Some("NONE"),
                },
                same_repo.clone(),
            ),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::TrustedSameRepo { number: 7 }
    );

    // 7. Missing identity -> Unresolved
    assert!(matches!(
        classify_pull(
            &sample_pr(
                8,
                false,
                SampleActor {
                    user_type: "User",
                    login: "alice",
                    id: 20,
                    node_id: "U20",
                    assoc: None,
                },
                same_repo.clone(),
            ),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::Unresolved {
            number: Some(8),
            ..
        }
    ));

    // 8. Outside: fork from anyone, deleted fork (null repo), and same-repo outsider.
    assert!(matches!(
        classify_pull(
            &sample_pr(
                9,
                false,
                SampleActor {
                    user_type: "User",
                    login: "owner-fork",
                    id: 30,
                    node_id: "U30",
                    assoc: Some("OWNER"),
                },
                fork_repo,
            ),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::Outside(c) if c.number == 9
    ));
    assert!(matches!(
        classify_pull(
            &sample_pr(
                10,
                false,
                SampleActor {
                    user_type: "User",
                    login: "gone-fork",
                    id: 31,
                    node_id: "U31",
                    assoc: Some("NONE"),
                },
                Value::Null,
            ),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::Outside(c) if c.number == 10
    ));
    assert!(matches!(
        classify_pull(
            &sample_pr(
                11,
                false,
                SampleActor {
                    user_type: "User",
                    login: "first-timer",
                    id: 32,
                    node_id: "U32",
                    assoc: Some("FIRST_TIME_CONTRIBUTOR"),
                },
                same_repo,
            ),
            "acme/widget",
            &bar,
            &ctx,
        ),
        ContributionPullClass::Outside(c) if c.number == 11
    ));

    Ok(())
}
