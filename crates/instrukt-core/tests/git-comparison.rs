//! Focused real-Git integration tests for `instrukt_core::git::compare_pull_isolated`
//! (`project/instrukt/spec/feature/runner/outside-contributions`).

use std::path::Path;
use std::process::Command;

use instrukt_core::fsx;
use instrukt_core::git::{
    ComparisonError, ComparisonLimits, EntryContent, EntryMode, IsolatedComparison,
    IsolatedComparisonRequest, compare_pull_isolated,
};
use instrukt_core::ids::CommitSha;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let mut cmd = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    let out = cmd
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

    fn compare(&self, pull_number: u64, head: &CommitSha) -> TestResult<IsolatedComparison> {
        Ok(compare_pull_isolated(&IsolatedComparisonRequest {
            remote_url: self.bare_url()?,
            pull_number,
            expected_head: head,
            target_branch: "main",
            auth_token: None,
            limits: ComparisonLimits::default(),
        })?)
    }
}

#[test]
fn move_emits_both_paths_without_rename_detection() -> TestResult {
    let fx = GitFixture::new()?;
    fx.reset_to_main()?;
    git(
        &fx.work_path,
        &["mv", ".github/workflows/ci.yml", "moved-ci.yml"],
    )?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "move workflow"])?;
    let sha = fx.publish_pr(1)?;
    let cmp = fx.compare(1, &sha)?;
    assert_eq!(cmp.merge_base, fx.base_sha);
    let paths: Vec<&str> = cmp.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, vec![".github/workflows/ci.yml", "moved-ci.yml"]);
    assert_eq!(
        cmp.entries[0].old_content,
        EntryContent::Blob(b"name: ci\n".to_vec())
    );
    assert_eq!(cmp.entries[0].new_content, EntryContent::Absent);
    assert_eq!(cmp.entries[1].old_content, EntryContent::Absent);
    assert_eq!(
        cmp.entries[1].new_content,
        EntryContent::Blob(b"name: ci\n".to_vec())
    );
    Ok(())
}

#[test]
fn mode_only_change_preserves_modes_and_marks_unchanged_blob() -> TestResult {
    let fx = GitFixture::new()?;
    fx.reset_to_main()?;
    git(&fx.work_path, &["update-index", "--chmod=+x", "run.sh"])?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "chmod script"])?;
    let sha = fx.publish_pr(2)?;
    let cmp = fx.compare(2, &sha)?;

    let run_sh = cmp
        .entries
        .iter()
        .find(|e| e.path == "run.sh")
        .ok_or("missing run.sh")?;
    assert_eq!(run_sh.old_mode, EntryMode::RegularFile);
    assert_eq!(run_sh.new_mode, EntryMode::ExecutableFile);
    assert_eq!(run_sh.old_content, EntryContent::UnchangedBlob);
    assert_eq!(run_sh.new_content, EntryContent::UnchangedBlob);
    Ok(())
}

#[test]
fn binary_blob_change_reads_raw_old_and_new_bytes() -> TestResult {
    let fx = GitFixture::new()?;
    fx.reset_to_main()?;
    fsx::write(fx.work_path.join("blob.bin"), b"\x00\x09\x08\x07\x06\x05")?;
    git(&fx.work_path, &["add", "blob.bin"])?;
    git(
        &fx.work_path,
        &["commit", "--quiet", "-m", "replace binary"],
    )?;
    let sha = fx.publish_pr(3)?;
    let cmp = fx.compare(3, &sha)?;

    let blob = cmp
        .entries
        .iter()
        .find(|e| e.path == "blob.bin")
        .ok_or("missing blob.bin")?;
    assert_eq!(
        blob.old_content,
        EntryContent::Blob(b"\x00\x01\x02\x03".to_vec())
    );
    assert_eq!(
        blob.new_content,
        EntryContent::Blob(b"\x00\x09\x08\x07\x06\x05".to_vec())
    );
    Ok(())
}

#[test]
fn gitlink_addition_records_raw_commit_oid_without_traversing_submodule() -> TestResult {
    let fx = GitFixture::new()?;
    fx.reset_to_main()?;
    let cacheinfo = format!("160000,{},submod", fx.base_sha.as_str());
    git(
        &fx.work_path,
        &["update-index", "--add", "--cacheinfo", &cacheinfo],
    )?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "add gitlink"])?;
    let sha = fx.publish_pr(4)?;
    let cmp = fx.compare(4, &sha)?;

    let submod = cmp
        .entries
        .iter()
        .find(|e| e.path == "submod")
        .ok_or("missing submod")?;
    assert_eq!(submod.new_mode, EntryMode::Gitlink);
    assert_eq!(submod.new_content, EntryContent::Gitlink(fx.base_sha));
    Ok(())
}

#[test]
fn gitattributes_filter_and_eol_rules_do_not_alter_raw_blob_bytes() -> TestResult {
    let fx = GitFixture::new()?;
    fx.reset_to_main()?;
    fsx::write(
        fx.work_path.join(".gitattributes"),
        b"*.txt filter=custom text eol=lf\n",
    )?;
    // Write a raw CRLF blob directly into the object store so Git's `add` does
    // not normalize it, then verify `compare_pull_isolated` reads raw bytes
    // without applying `.gitattributes` filters or EOL conversion.
    let raw_crlf_path = fx.work_path.join("raw-crlf.tmp");
    fsx::write(&raw_crlf_path, b"Guide\r\n")?;
    let raw_oid = git(
        &fx.work_path,
        &[
            "hash-object",
            "-w",
            "--no-filters",
            raw_crlf_path.to_str().ok_or("utf8")?,
        ],
    )?;
    fsx::remove_file(&raw_crlf_path)?;
    git(
        &fx.work_path,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{raw_oid},crlf.txt"),
        ],
    )?;
    git(&fx.work_path, &["add", ".gitattributes"])?;
    git(
        &fx.work_path,
        &["commit", "--quiet", "-m", "add raw crlf and gitattributes"],
    )?;
    let sha = fx.publish_pr(5)?;
    let cmp = fx.compare(5, &sha)?;

    let crlf = cmp
        .entries
        .iter()
        .find(|e| e.path == "crlf.txt")
        .ok_or("missing crlf.txt")?;
    assert_eq!(crlf.new_content, EntryContent::Blob(b"Guide\r\n".to_vec()));
    Ok(())
}

#[test]
fn moved_head_fails_closed_with_head_moved() -> TestResult {
    let fx = GitFixture::new()?;
    fx.reset_to_main()?;
    fsx::write(fx.work_path.join("hello.txt"), b"changed\n")?;
    git(&fx.work_path, &["add", "hello.txt"])?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "change"])?;
    let _sha = fx.publish_pr(10)?;
    let err = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 10,
        expected_head: &fx.base_sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits::default(),
    });
    assert!(matches!(err, Err(ComparisonError::HeadMoved { .. })));
    Ok(())
}

#[test]
fn file_count_resource_limit_fails_closed() -> TestResult {
    let fx = GitFixture::new()?;
    fx.reset_to_main()?;
    fsx::write(fx.work_path.join("a.txt"), b"a\n")?;
    fsx::write(fx.work_path.join("b.txt"), b"b\n")?;
    git(&fx.work_path, &["add", "a.txt", "b.txt"])?;
    git(&fx.work_path, &["commit", "--quiet", "-m", "two files"])?;
    let sha = fx.publish_pr(11)?;
    let err = compare_pull_isolated(&IsolatedComparisonRequest {
        remote_url: fx.bare_url()?,
        pull_number: 11,
        expected_head: &sha,
        target_branch: "main",
        auth_token: None,
        limits: ComparisonLimits {
            max_files: 1,
            ..ComparisonLimits::default()
        },
    });
    assert!(matches!(err, Err(ComparisonError::ResourceLimit(_))));
    Ok(())
}

#[test]
fn criss_cross_merge_fails_closed_with_ambiguous_merge_base() -> TestResult {
    let fx = GitFixture::new()?;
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
